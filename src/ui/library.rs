//! Left panel: the project browser - Premiere's project panel. The same code draws two panes: Library
//! (`tab` 0) and Media Browser (`tab` 1, `Pane::MediaBrowser`), each with its own `LibraryState`.
//!
//! "Project" is what the project contains, drawn as a real file explorer: nested folders, the
//! sequences and the assets under them, and move-by-drag onto a folder row. "Browse" reads the disk
//! instead: the recent files from settings.json plus the folders the user linked, one directory level
//! read per expansion (never an eager recursive walk - that hangs the UI on a media drive) and only
//! inside a node the user linked or opened.
//!
//! ---- ws:library-surface ----
//! The header is ONE row: search (fills) · Filter ▾ · View ▾ · + Import. Everything else is a
//! right-click away, built from `ui::menu` rows so labels, icons and shortcuts match the menu bar: the
//! empty area (import, new folder / sequence / adjustment layer, link folder, remove unused,
//! consolidate, sort, columns, clear recent), an asset (open in Source, add to timeline, rename a
//! subclip, Info…, label, subclip, relink, convert, compress, remove), a sequence row (open, add,
//! rename, delete - drag it onto the timeline to nest it), a folder, a file on disk, the column header
//! (columns + sort). There is no inline preview: a click only selects, a double-click plays the item
//! in the Source monitor, and right-click ▸ Info… is the one window where an asset's description,
//! tags, label and folder are edited (and a recent file's tags).
//!
//! Selection is multi and ordered: a click replaces it, Ctrl+click toggles one item, Shift+click takes
//! the range from the anchor, Ctrl+A takes every row, and a drag across empty space rubber-bands.
//! Folders are rows / cards like files, in the same selection (double-click opens one). The bulk menu
//! (add / insert / overwrite / new sequence) and a drag of the selection keep its click order.
//! `LibraryState.selected` / `sel_path` are the anchor inside the set - app.rs writes `selected` after
//! an import, and `show` notices that write and collapses the set onto it. An item's menu acts on the
//! whole selection when the item is part of it.
//!
//! Every file row and tile carries a picture: the cached thumbnail, or a painted glyph while there is
//! none - a speaker for audio, a film strip for video, a camera for stills, a sheet stack for the rest.
//! Filter ▾ and View ▾ work over both views: search (name/tags/description), kind (All/Video/Audio/
//! Image/Seq, Short SFX ≤ 10 s, Music > 10 s), label colours, "Unused only", sort, List/Gallery
//! (`LibraryState.view`) and the zoom (`LibraryState.zoom`, View ▾ Size and Ctrl+Scroll) that scales
//! both gallery tiles and row thumbnails. A search or a filter flattens "Project" into its hits, the way
//! an explorer shows search results.
//! Under the tree, "Project" also lists the node graphs the project can reuse (clips that render from one,
//! saved graph presets: `reuse_ui`). Effects, looks and adjustment layers are Gallery cards now (the
//! Gallery's Effects / Looks / Templates tabs), so they are not repeated here.

use crate::engine::linked_bins::State as LinkedState;
use crate::hotkeys::Action;
use crate::media::proxy::ProxyStatus;
use crate::media::thumbs::ThumbCache;
use crate::model::{ClipKind, EffectKind, Id, Project, SmartBin};
use crate::settings::{RecentAsset, Settings};
use crate::theme::Palette;
use crate::ui::confirm::{self, ConfirmAction};
use crate::ui::menu;
use crate::ui::tools::{draw_glyph, icon_button, Glyph};
use crate::ui::{duration_text, label_color, DragPayload};
use eframe::egui::{self, RichText};
use std::collections::HashSet;
use std::path::PathBuf;

// ---- ws:media-library ----
/// Every cell a list row can show after the name (`Settings.library_columns` picks and orders them).
pub(crate) const COLUMNS: &[&str] = &["kind", "duration", "fps", "size", "label", "tags", "proxy"];

#[derive(Default)]
pub struct LibraryState {
    /// 0 = Library (what the project contains), 1 = Media Browser (recent files + the linked folders).
    /// Fixed per pane: App keeps one state for each.
    pub tab: usize,
    /// Anchor of the selection: the asset a click landed on (and Shift+click ranges from).
    /// app.rs writes it straight after an import - `show` spots that and collapses the set onto it.
    pub selected: Option<Id>,
    /// Same, for a selected file that is not a project asset.
    pub sel_path: Option<String>,
    /// The whole selection (Ctrl / Shift click, rubber band); the anchor above is one of these.
    pub sel_ids: Vec<Id>,
    pub sel_paths: Vec<String>,
    /// Project folders in the selection (their full "a/b" name).
    pub sel_folders: Vec<String>,
    /// The selection anchor when it is a sequence (double-click opens it).
    pub sel_seq: Option<Id>,
    /// Sequences in the selection (click, Ctrl / Shift click, rubber band).
    pub sel_seqs: Vec<Id>,
    /// `selected` as of the end of the last frame - the only way to tell app.rs's write from ours.
    pub seen_selected: Option<Id>,
    pub search: String,
    /// 0 All, 1 Video, 2 Audio, 3 Image, 4 Sequences, 5 Short SFX, 6 Music
    pub kind_filter: u8,
    /// 0 = any, 1..=8 = LABEL_COLORS index + 1
    pub label_filter: u8,
    pub unused_only: bool,
    /// 0 name, 1 duration, 2 kind, 3 recently added
    pub sort: u8,
    /// 0 = list rows, 1 = thumbnail gallery. Applies to both tabs.
    pub view: u8,
    /// Thumbnail scale, `ZOOM_MIN..=ZOOM_MAX`. 0 = never set, read as 1.
    pub zoom: f32,
    /// The folder clicked in the tree - highlighted, and the subtree a search is limited to.
    /// None = all folders, Some("") = root only, Some(name) = that folder (+ subfolders)
    pub folder: Option<String>,
    /// Tree nodes whose open state differs from the default (project folders start open, Recent and
    /// folders on disk start closed). Keys: "recent", "f:<folder>", `dir_key(path)`.
    pub flipped: Vec<String>,
    /// `flipped` from the instant the search box went from empty to non-empty; restored verbatim the
    /// instant it goes back to empty. `None` while not searching - doubles as that flag, so no separate
    /// bool tracks "was searching last frame" (see `sync_search_expand`).
    pub search_flipped: Option<Vec<String>>,
    /// Keys the CURRENT search has already auto-opened, so each is forced open exactly once - a user
    /// re-collapsing one mid-search must stick, not fight a per-frame re-open. Cleared with the search.
    pub search_opened: Vec<String>,
    /// (folder being renamed, edit buffer = new last segment)
    pub rename_folder: Option<(String, String)>,
    /// (parent, edit buffer) - "" parent = top level
    pub new_folder: Option<(String, String)>,
    /// Tag edit buffer for the asset in the Info window (avoids the comma being eaten while typing).
    pub tags_for: Option<Id>,
    pub tags_buf: String,
    /// (sequence being renamed, edit buffer)
    pub rename_seq: Option<(Id, String)>,
    /// (subclip being renamed, edit buffer) - a subclip's name is its `description`.
    pub rename_asset: Option<(Id, String)>,
    /// (asset, time) of a click on an already-selected asset's name: a second of stillness starts a rename.
    pub rename_arm: Option<(Id, f64)>,
    /// The item right-click ▸ Info… opened (None = the window is closed).
    info: Option<Pick>,
    /// Same, for a recent file in the Info window (its tags live on its `RecentAsset`).
    pub recent_tags_for: Option<String>,
    pub recent_tags_buf: String,
    /// One-level directory listings, keyed by folder path: (entry path, is a folder), folders first,
    /// None = unreadable. Only ever filled for a node the user expanded; dropped on Refresh / unlink.
    pub dirs: Vec<(String, Option<Vec<(String, bool)>>)>,
    // ---- ws:media-library ----
    /// Assets whose file is missing on disk - the ONE offline set: `ui::app::media_sync::tick`
    /// rescans it every 2 s, `App::asset_status` reads it, the rows/tiles/preview badge it. Lives here
    /// (not serialized) because the rows have no `App` to ask.
    pub offline: HashSet<Id>,
    /// The pointer was over the pane last frame - gates the keyboard navigation (`keyboard`).
    pub hovered: bool,
    /// Asset rows in the order they were drawn last frame - what Up/Down walk.
    pub visible: Vec<Id>,
    /// Every selectable row drawn last frame, in draw order - what Ctrl+A selects.
    all: Vec<Pick>,
    /// "Save filter…" name field open (the buffer) - a Smart Bin is born when it commits.
    pub new_bin: Option<String>,
    /// Linked bins' folder listings, on-demand durations and the folder watch (see `engine::linked_bins`).
    pub linked: crate::engine::linked_bins::Cache,
    /// Shift+click opened this tree node (its key) with everything below it: each bin under it opens as it
    /// is drawn - a linked bin's deeper levels too, as they are listed. A plain toggle anywhere ends it.
    pub expand_under: Option<String>,
}

/// Names of `kind_filter` values (index = value), as the Filter menu and the chips say them.
const KIND_NAMES: [&str; 7] = ["All", "Video", "Audio", "Image", "Seq", "Short SFX", "Music"];

/// Folders on disk a Shift+click opens below the clicked one (each level is a read; a whole drive is not).
const EXPAND_DISK_DEPTH: usize = 3;

#[derive(Default)]
pub struct LibraryResponse {
    pub import: bool,
    /// "Import folder as bin…" (header button, empty state, right-click menu): the app opens the picker.
    pub import_folder: bool,
    /// Where the header's folder button was drawn (tests find it here: its id is scoped to the pane's Ui).
    pub folder_button: Option<egui::Rect>,
    /// A folder was just linked: bring the Media Browser pane (where linked folders live) forward.
    pub show_browser: bool,
    /// Assets to put on the timeline, back to back in THIS order (the selection's click order).
    pub add_to_timeline: Vec<Id>,
    /// Files on disk to import and then place after `add_to_timeline`, in order.
    pub add_paths: Vec<PathBuf>,
    /// Where those two land.
    pub place: PlaceAt,
    /// Build a new sequence from them (in order) and open it, instead of placing them in this one.
    pub new_sequence: bool,
    /// Files to import into the library (and select).
    pub open_paths: Vec<PathBuf>,
    /// Assets to remove from the project (the app pushes undo and toasts an Undo).
    pub remove: Vec<Id>,
    /// The project changed (folders / tags / labels edited) - app pushes undo via `undo` first.
    pub edited: bool,
    /// settings.recent_assets changed (tags / labels / pins / removals) - app saves settings.
    pub settings_changed: bool,
    /// (asset id, target extension) - start a Convert To… with the default options.
    pub convert: Vec<(Id, String)>,
    /// ws:parity-editing: Export Each As ▸ format - the assets, written to a folder the app asks for.
    pub batch_export: Option<(Vec<Id>, String)>,
    /// ws:parity-editing: Make Montage from these assets (in Library order).
    pub montage: Option<Vec<Id>>,
    /// Source paths whose proxy should be rebuilt (the app releases decoders, deletes, rescans).
    pub regen_proxy: Vec<String>,
    /// Per-source proxy choice from the Proxies menu: (asset id, None = auto / Some(on)).
    pub proxy_mode: Vec<(crate::model::Id, Option<bool>)>,
    /// Asset for which the app should open the Convert To… options dialog.
    pub convert_dialog: Option<Id>,
    /// Asset for which the app should open the Compress… dialog.
    pub compress: Option<Id>,
    /// Sequence to open for editing (a sequence row double-clicked, or its menu ▸ Open).
    pub open_sequence: Option<Id>,
    // ---- ws:library-surface ----
    /// A sequence row's menu ▸ Add to timeline: nest it at the playhead.
    pub add_sequence: Option<Id>,
    /// A sequence was deleted (its name) - the app toasts an Undo.
    pub deleted_sequence: Option<String>,
    /// Show this in the Source monitor: (file, its library asset when it is one, play it). A click
    /// pauses on the first frame, a double-click plays.
    pub source: Option<(PathBuf, Option<Id>, bool)>,
    // ---- ws:audio-visualizer ----
    /// Audio assets to place at the playhead, each with a linked visualizer layer.
    pub add_with_visualizer: Vec<Id>,
    // ---- ws:player-metadata ----
    /// Apply metadata preset (index into `Settings::metadata_presets`) to these assets' files.
    pub metadata_preset: Option<(Vec<Id>, usize)>,
    /// Open Settings ▸ Metadata.
    pub metadata_settings: bool,
    /// Template names to place at the playhead.
    pub place_template: Vec<String>,
    /// The user asked to import media from a URL (the app opens the Import URL window).
    pub import_url: bool,
    /// feat/reference-clips: "Find a Reference" was picked (the app shows that pane).
    pub find_reference: bool,
    // ---- ws:parity-formats ----
    /// Right-click ▸ Generate ▸ a generator: the app draws it into a clip in the Generated bin.
    pub generate: Option<crate::engine::synth::GenKind>,
    /// "Edit labels…" was picked in a label menu - the app opens the label editor (Inspector).
    pub edit_labels: bool,
    /// An effect kind picked in the reuse sections - the app adds it to every selected visual clip.
    pub add_effect: Option<EffectKind>,
    /// Index into `Settings::effect_presets` to apply to the selection (chain or node graph).
    pub apply_preset: Option<usize>,
    /// Clip whose node graph should be copied onto the selection.
    pub copy_graph: Option<Id>,
    /// ---- ws:forgiveness ----
    /// Remove Unused ran (instant, never confirmed) and removed `n` assets - the app toasts an Undo.
    pub removed_unused: Option<usize>,
    // ---- ws:media-library ----
    /// Offline assets to relink - the app opens a folder picker, then `media_sync::start_relink`.
    pub relink: Vec<Id>,
    /// A linked bin's menu ▸ Convert to regular bin: the app imports every file under it.
    pub convert_bin: Option<String>,
    /// Files from a linked bin to make assets now (menu ▸ Add to the project) - never opened as the project.
    pub import_paths: Vec<PathBuf>,
    // ---- ws:forum-ui ----
    /// Item menu ▸ Replace Media…: the app asks for a file, then `media.replace` repoints the asset.
    pub replace_media: Option<Id>,
    // ---- ws:parity-io ----
    /// Open Media Properties for this asset (item menu ▸ Properties…, the Info window's button).
    pub properties: Option<Id>,
}

/// The bulk menu's placement verbs.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub enum PlaceAt {
    #[default]
    Playhead,
    /// After the last clip of the open sequence.
    End,
    /// Ripple the tracks open at the playhead.
    Insert,
    Overwrite,
}

/// The timeline verbs every bulk menu starts with; true when one was picked (it set `resp.place` /
/// `new_sequence`) - the caller then fills in the targets.
fn place_verbs(ui: &mut egui::Ui, resp: &mut LibraryResponse) -> bool {
    let verbs = [
        (Some(Glyph::Append), "Add to timeline at playhead", crate::hotkeys::words("Enter"), PlaceAt::Playhead),
        (None, "Append at sequence end", "", PlaceAt::End),
        (None, "Insert at playhead", "", PlaceAt::Insert),
        (None, "Overwrite at playhead", "", PlaceAt::Overwrite),
    ];
    for (g, label, key, at) in verbs {
        if menu::row(ui, g, label, key).clicked() {
            resp.place = at;
            return true;
        }
    }
    if menu::row(ui, Some(Glyph::Sequence), "New sequence from selection", "").clicked() {
        resp.new_sequence = true;
        return true;
    }
    false
}

// ---- ws:media-library ----

/// What the keyboard asked the app to do with the library selection (see `keyboard` / `nav`).
#[derive(Default, Debug, PartialEq)]
pub struct LibraryNav {
    pub add_to_timeline: Vec<Id>,
    pub remove: Vec<Id>,
    /// The Mac's delete key was pressed with nothing selected here: it stays with the pane under the pointer.
    pub nothing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NavKey {
    Up,
    Down,
    /// Enter: add the selection to the timeline at the playhead.
    Open,
    Delete,
}

/// The ids a keyboard action acts on: the whole selection, else the anchor.
fn nav_targets(state: &LibraryState) -> Vec<Id> {
    if state.sel_ids.is_empty() {
        state.selected.into_iter().collect()
    } else {
        state.sel_ids.clone()
    }
}

/// One keyboard step over `state.visible` (the rows as drawn last frame): Up/Down move the anchor
/// (and collapse the selection onto it, like a plain click), Open/Delete report the targets.
pub fn nav(state: &mut LibraryState, key: NavKey) -> LibraryNav {
    let mut out = LibraryNav::default();
    match key {
        NavKey::Up | NavKey::Down => {
            let n = state.visible.len();
            if n == 0 {
                return out;
            }
            let cur = state.selected.and_then(|id| state.visible.iter().position(|x| *x == id));
            let next = match (key, cur) {
                (NavKey::Down, None) => 0,
                (NavKey::Down, Some(i)) => (i + 1).min(n - 1),
                (_, None) => n - 1,
                (_, Some(i)) => i.saturating_sub(1),
            };
            let pick = Pick::Asset(state.visible[next]);
            state.clear_set();
            state.add_sel(&pick);
            state.set_anchor(&pick);
        }
        NavKey::Open => out.add_to_timeline = nav_targets(state),
        NavKey::Delete => {
            out.remove = nav_targets(state);
            state.clear_sel();
        }
    }
    out
}

/// Consume this frame's navigation keys (the caller has already checked the pane is hovered) and fold them through `nav`. Ctrl+A selects every row (before the timeline's
/// Select All sees it). Runs from a FRAME_HOOK, before `Hotkeys::poll`
/// would hand ArrowUp/Down/Enter/Delete to the timeline. Space is left alone: it stays Play/Pause (the
/// Source monitor's when it holds the clicked item, else the timeline's), never "add to timeline".
/// Delete is taken only with something selected here (else it is about the timeline's clips, wherever the pointer
/// rests), and the focused widget keeps its own (`ui::Keyboard`: a button Enter and the arrows, a text box all).
pub fn keyboard(state: &mut LibraryState, ctx: &egui::Context) -> LibraryNav {
    let kb = crate::ui::keyboard(ctx);
    let free = |m, k| !kb.keeps(&egui::KeyboardShortcut::new(m, k));
    let delete = state.any_selected();
    let nothing = cfg!(target_os = "macos")
        && !delete
        && free(egui::Modifiers::NONE, egui::Key::Backspace)
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace));
    let keys: Vec<NavKey> = ctx.input_mut(|i| {
        [
            (egui::Key::ArrowUp, NavKey::Up),
            (egui::Key::ArrowDown, NavKey::Down),
            (egui::Key::Enter, NavKey::Open),
            (egui::Key::Delete, NavKey::Delete),
            #[cfg(target_os = "macos")]
            (egui::Key::Backspace, NavKey::Delete),
        ]
        .into_iter()
        .filter(|(k, n)| free(egui::Modifiers::NONE, *k) && (delete || *n != NavKey::Delete))
        .filter(|(k, _)| i.consume_key(egui::Modifiers::NONE, *k))
        .map(|(_, n)| n)
        .collect()
    });
    if free(egui::Modifiers::NONE, egui::Key::F2) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2)) {
        if let Some(id) = nav_targets(state).first() {
            state.rename_asset = Some((*id, String::new()));
        }
    }
    if free(egui::Modifiers::COMMAND, egui::Key::A) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)) {
        select_all(state);
    }
    let mut out = LibraryNav { nothing, ..Default::default() };
    for k in keys {
        let r = nav(state, k);
        out.add_to_timeline.extend(r.add_to_timeline);
        out.remove.extend(r.remove);
    }
    out
}

/// What dragging this item carries: the whole selection, in its order, when the item is part of a
/// multi-selection - else just the item.
fn drag_payload(st: &LibraryState, pick: Pick) -> DragPayload {
    match pick {
        Pick::Asset(id) if st.sel_ids.len() > 1 && st.sel_ids.contains(&id) => DragPayload::Assets(st.sel_ids.clone()),
        Pick::Asset(id) => DragPayload::Asset(id),
        Pick::Path(p) if st.sel_paths.len() > 1 && st.sel_paths.contains(&p) => {
            DragPayload::Paths(st.sel_paths.iter().filter(|p| !std::path::Path::new(p).is_dir()).cloned().collect())
        }

        Pick::Path(p) | Pick::Folder(p) => DragPayload::Path(p),
        Pick::Seq(id) => DragPayload::Sequence(id),
    }
}

/// Ctrl+A: every row drawn last frame, in display order (the anchor stays where it was).
fn select_all(state: &mut LibraryState) {
    state.clear_set();
    for p in state.all.clone() {
        state.add_sel(&p);
    }
}

/// The current filter as a Smart Bin query: `[kind:N] [label:N] [unused] [q:<search text>]` - the
/// search text goes last and verbatim, so it can hold anything (even "kind:" or "unused").
pub fn bin_query(state: &LibraryState) -> String {
    let mut q = String::new();
    if state.kind_filter != 0 {
        q.push_str(&format!("kind:{} ", state.kind_filter));
    }
    if state.label_filter != 0 {
        q.push_str(&format!("label:{} ", state.label_filter));
    }
    if state.unused_only {
        q.push_str("unused ");
    }
    let s = state.search.trim();
    if !s.is_empty() {
        q.push_str(&format!("q:{s}"));
    }
    q.trim().to_string()
}

/// Apply a Smart Bin query to the filter fields (the inverse of `bin_query`; unknown tokens are ignored).
pub fn apply_bin(state: &mut LibraryState, query: &str) {
    state.kind_filter = 0;
    state.label_filter = 0;
    state.unused_only = false;
    state.search.clear();
    let (head, search) = match query.find("q:") {
        Some(i) => (&query[..i], &query[i + 2..]),
        None => (query, ""),
    };
    for tok in head.split_whitespace() {
        if let Some(v) = tok.strip_prefix("kind:") {
            state.kind_filter = v.parse().unwrap_or(0);
        } else if let Some(v) = tok.strip_prefix("label:") {
            state.label_filter = v.parse().unwrap_or(0);
        } else if tok == "unused" {
            state.unused_only = true;
        }
    }
    state.search = search.trim().to_string();
}

/// Is any filter narrowing the list? (what a Smart Bin would save)
fn filter_active(state: &LibraryState) -> bool {
    !state.search.trim().is_empty() || state.kind_filter != 0 || state.label_filter != 0 || state.unused_only
}

/// "1.2 MB" style file size.
fn size_text(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.2} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else {
        format!("{:.0} KB", (b / 1e3).max(1.0))
    }
}

/// What a row shows as its name: a subclip's own name (its `description`) when it has one, else the
/// file name - subclips share the parent's path, so the file name alone would repeat it.
fn display_name(p: &Project, a: &crate::model::Asset) -> String {
    if a.parent.is_some() && !a.description.is_empty() {
        a.description.clone()
    } else {
        p.asset_names.get(&a.id).cloned().unwrap_or_else(|| a.name())
    }
}

/// (name, colour) of every `Project.labels` entry, snapshotted once per frame.
type Labels = Vec<(String, [u8; 3])>;

/// What a label menu returned.
enum LabelPick {
    Set(u8),
    Edit,
}

/// One selectable thing in the browser: a project asset, a file or folder on disk, or a project folder.
#[derive(Clone, PartialEq, Debug)]
enum Pick {
    Asset(Id),
    Path(String),
    Folder(String),
    Seq(Id),
}

/// Project mutations collected during the frame, applied after all widgets (one undo per gesture).
enum LibOp {
    AssetLabel(Id, u8),
    AssetFolder(Id, String),
    AssetDesc(Id, String),
    AssetName(Id, String),
    AssetTags(Id, Vec<String>),
    FolderNew(String),
    FolderRename(String, String),
    FolderDelete(String),
    LinkFolder(String),
    UnlinkFolder(String),
    UnlinkBin(String),
    RelinkBin(String, String),
    SeqNew,
    SeqRename(Id, String),
    SeqDelete(Id),
    RemoveUnused,
    // ---- ws:media-library ----
    SmartBinSave(SmartBin),
    SmartBinDelete(usize),
}

/// The frame the Source monitor's player produced this update, with its pixel size (`source_ui`
/// paints it).
#[derive(Clone, Copy)]
pub struct PreviewFrame {
    pub tex: egui::TextureId,
    pub size: [u32; 2],
    pub playing: bool,
}

/// `thumbs`: the app's ThumbCache, so rows and tiles can show a picture. None (no cache / headless)
/// draws the painted fallback instead.
/// `ytdlp` = yt-dlp was found at start-up; "Import from URL…" only exists when it is installed.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    state: &mut LibraryState,
    project: &mut Project,
    settings: &mut Settings,
    thumbs: Option<&mut ThumbCache>,
    palette: &Palette,
    ytdlp: bool,
    undo: &mut dyn FnMut(&Project),
) -> LibraryResponse {
    let mut resp = LibraryResponse::default();
    let labels: Labels = project.labels.iter().map(|l| (l.name.clone(), l.color)).collect();
    let mut thumbs = thumbs;
    state.zoom = if state.zoom > 0.0 { state.zoom.clamp(ZOOM_MIN, ZOOM_MAX) } else { 1.0 };
    state.hovered = ui.rect_contains_pointer(ui.max_rect());
    external_select(state);
    state.sel_ids.retain(|id| project.asset(*id).is_some());
    browser(ui, state, project, settings, &mut thumbs, &labels, palette, ytdlp, &mut resp, undo);
    state.seen_selected = state.selected;
    resp
}

/// app.rs sets `selected` on its own after an import or a "reveal in library"; the multi-selection
/// follows that write (and only that one - our own writes go through `set_anchor`).
fn external_select(state: &mut LibraryState) {
    if state.selected == state.seen_selected {
        return;
    }
    state.clear_set();
    state.sel_path = None;
    if let Some(id) = state.selected {
        state.sel_ids.push(id);
    }
}

impl LibraryState {
    /// "Clear filter": search, kind, label and "Unused only" - the whole tree comes back.
    pub fn clear_filters(&mut self) {
        self.search.clear();
        self.kind_filter = 0;
        self.label_filter = 0;
        self.unused_only = false;
    }

    /// Something is picked that Add to Timeline can place.
    pub fn has_media_selected(&self) -> bool {
        !nav_targets(self).is_empty()
    }

    fn any_selected(&self) -> bool {
        self.has_media_selected()
            || self.sel_path.is_some()
            || !(self.sel_paths.is_empty() && self.sel_folders.is_empty() && self.sel_seqs.is_empty())
    }

    /// Empty the set, keeping the anchor.
    fn clear_set(&mut self) {
        self.sel_ids.clear();
        self.sel_paths.clear();
        self.sel_folders.clear();
        self.sel_seqs.clear();
    }

    /// The Media Browser pane's state: the disk view.
    pub fn media_browser() -> Self {
        Self { tab: 1, ..Default::default() }
    }

    fn has(&self, p: &Pick) -> bool {
        match p {
            Pick::Asset(id) => self.sel_ids.contains(id),
            Pick::Path(s) => self.sel_paths.iter().any(|x| x == s),
            Pick::Folder(s) => self.sel_folders.iter().any(|x| x == s),
            Pick::Seq(id) => self.sel_seqs.contains(id),
        }
    }

    /// The selection anchor: the item Shift-click ranges from.
    fn anchor(&self) -> Option<Pick> {
        if let Some(id) = self.sel_seq {
            return Some(Pick::Seq(id));
        }
        match (self.selected, &self.sel_path) {
            (Some(id), _) => Some(Pick::Asset(id)),
            (None, Some(p)) => Some(p.strip_prefix('\0').map_or(Pick::Path(p.clone()), |f| Pick::Folder(f.into()))),
            _ => None,
        }
    }

    fn set_anchor(&mut self, p: &Pick) {
        match p {
            Pick::Asset(id) => (self.selected, self.sel_path) = (Some(*id), None),
            Pick::Path(s) => (self.selected, self.sel_path) = (None, Some(s.clone())),
            // ponytail: a folder anchor rides in sel_path behind a NUL (no path contains one)
            Pick::Folder(s) => (self.selected, self.sel_path) = (None, Some(format!("\0{s}"))),
            Pick::Seq(id) => (self.selected, self.sel_path, self.sel_seq) = (None, None, Some(*id)),
        }
        self.seen_selected = self.selected;
    }

    fn add_sel(&mut self, p: &Pick) {
        if self.has(p) {
            return;
        }
        match p {
            Pick::Asset(id) => self.sel_ids.push(*id),
            Pick::Path(s) => self.sel_paths.push(s.clone()),
            Pick::Folder(s) => self.sel_folders.push(s.clone()),
            Pick::Seq(id) => self.sel_seqs.push(*id),
        }
    }

    fn drop_sel(&mut self, p: &Pick) {
        match p {
            Pick::Asset(id) => self.sel_ids.retain(|x| x != id),
            Pick::Path(s) => self.sel_paths.retain(|x| x != s),
            Pick::Folder(s) => self.sel_folders.retain(|x| x != s),
            Pick::Seq(id) => self.sel_seqs.retain(|x| x != id),
        }
    }

    fn clear_sel(&mut self) {
        self.clear_set();
        self.selected = None;
        self.sel_path = None;
        self.seen_selected = None;
        self.sel_seq = None;
    }
}

/// One click on a row/tile, resolved against the rows as they were drawn this frame.
/// Plain replaces the selection, Ctrl toggles one item, Shift takes the range from the anchor (which
/// stays put, so a second Shift+click re-ranges from the same place, like every file explorer).
/// The set is ordered: click order, and a Shift range is the anchor then the rest in display order -
/// "Add to timeline" places in exactly this order.
fn apply_click(state: &mut LibraryState, rows: &[(Pick, egui::Rect)], pick: &Pick, ctrl: bool, shift: bool) {
    let at = |p: &Pick| rows.iter().position(|(q, _)| q == p);
    let anchor = state.anchor();
    state.sel_seq = None;
    if shift {
        if let (Some(a), Some(i), Some(j)) = (anchor.clone(), anchor.as_ref().and_then(&at), at(pick)) {
            state.clear_set();
            state.add_sel(&a);
            for (q, _) in &rows[i.min(j)..=i.max(j)] {
                state.add_sel(q);
            }
            if let Pick::Seq(id) = a {
                state.sel_seq = Some(id); // the anchor stays put
            }
            return;
        }
    }
    if ctrl {
        if state.has(pick) {
            state.drop_sel(pick);
        } else {
            state.add_sel(pick);
        }
    } else {
        state.clear_set();
        state.add_sel(pick);
    }
    state.set_anchor(pick);
}

/// Rubber band over empty space: press, move, and every row the band touches is selected. Derived from
/// the pointer each frame - no state to keep. A press that landed on a row is left alone: that gesture
/// belongs to the drag-and-drop source.
fn band_select(ui: &egui::Ui, state: &mut LibraryState, rows: &[(Pick, egui::Rect)], palette: &Palette) {
    let (down, origin, pos) =
        ui.input(|i| (i.pointer.primary_down(), i.pointer.press_origin(), i.pointer.interact_pos()));
    let (Some(origin), Some(pos)) = (origin, pos) else { return };
    let area = ui.clip_rect();
    if !down || !area.contains(origin) || (pos - origin).length() < 8.0 {
        return;
    }
    if egui::DragAndDrop::has_any_payload(ui.ctx()) || rows.iter().any(|(_, r)| r.contains(origin)) {
        return;
    }
    let band = egui::Rect::from_two_pos(origin, pos);
    ui.painter().rect(
        band,
        0.0,
        palette.selection.gamma_multiply(0.15),
        egui::Stroke::new(1.0, palette.selection),
        egui::StrokeKind::Inside,
    );
    state.clear_set();
    for (p, r) in rows {
        if band.intersects(*r) {
            state.add_sel(p);
        }
    }
}

// ---------- pure filter helpers ----------

/// What a library row calls an asset: "HTML" for a layer made from source (its file is only a cache).
fn asset_tag(a: &crate::model::Asset) -> &'static str {
    if a.html.is_some() {
        "HTML"
    } else {
        kind_tag(a.kind)
    }
}

fn kind_tag(k: ClipKind) -> &'static str {
    match k {
        ClipKind::Video => "V",
        ClipKind::Audio => "A",
        ClipKind::Image => "I",
        ClipKind::Text => "T",
        ClipKind::Sequence => "S",
        ClipKind::Shape => "Sh",
        ClipKind::Adjustment => "Adj",
        ClipKind::Browser => "Web",
    }
}

/// Case-insensitive match of the search text against name, tags, description and folder.
/// A search is about the FILE, so it matches the name and what the user wrote about it - never the
/// containing folder. Matching the folder meant searching "pop" returned every file that happened to sit
/// in a folder called pop, which is the opposite of narrowing.
fn matches_search(a: &crate::model::Asset, q: &str) -> bool {
    if q.is_empty() {
        return true;
    }
    let q = q.to_lowercase();
    a.name().to_lowercase().contains(&q)
        || a.description.to_lowercase().contains(&q)
        || a.tags.iter().any(|t| t.to_lowercase().contains(&q))
}

// ---- feat/reference-clips ----
/// The search text appears in this asset's transcribed reference quote (`Project::references`).
fn quote_matches(project: &Project, id: Id, q: &str) -> bool {
    let q = q.trim();
    !q.is_empty() && project.reference(id).is_some_and(|r| r.quote.to_lowercase().contains(&q.to_lowercase()))
}

/// Kind chip: 0 All, 1 Video, 2 Audio, 3 Image, 4 Sequences (assets never match), 5 Short SFX (audio
/// ≤ 10 s), 6 Music (audio > 10 s).
fn matches_kind(kind: ClipKind, duration: f64, f: u8) -> bool {
    match f {
        1 => kind == ClipKind::Video,
        2 => kind == ClipKind::Audio,
        3 => kind == ClipKind::Image,
        4 => false,
        5 => kind == ClipKind::Audio && duration <= 10.0,
        6 => kind == ClipKind::Audio && duration > 10.0,
        _ => true,
    }
}

/// Folder filter: None = all, "" = root only, name = that folder and its subfolders.
fn folder_ok(sel: Option<&str>, folder: &str) -> bool {
    match sel {
        None => true,
        Some("") => folder.is_empty(),
        Some(s) => {
            folder == s || (folder.len() > s.len() && folder.starts_with(s) && folder.as_bytes()[s.len()] == b'/')
        }
    }
}

fn kind_rank(k: ClipKind) -> u8 {
    match k {
        ClipKind::Video => 0,
        ClipKind::Audio => 1,
        ClipKind::Image => 2,
        ClipKind::Text => 3,
        ClipKind::Sequence => 4,
        ClipKind::Shape => 5,
        ClipKind::Adjustment => 6,
        ClipKind::Browser => 7,
    }
}

/// Rename a folder (and subfolders); assets follow.
fn rename_folder(project: &mut Project, old: &str, new: &str) {
    let swap = |s: &mut String| {
        if s == old {
            *s = new.to_string();
        } else if let Some(rest) = s.strip_prefix(&format!("{old}/")) {
            *s = format!("{new}/{rest}");
        }
    };
    for f in &mut project.folders {
        swap(f);
    }
    for a in &mut project.assets {
        swap(&mut a.folder);
    }
    for b in &mut project.linked_bins {
        swap(&mut b.bin);
    }
    project.folders.sort();
    project.folders.dedup();
}

/// Remove a sequence and every clip that uses it (main timeline, stash, other sequences).
fn delete_sequence(project: &mut Project, id: Id) {
    if project.editing == Some(id) {
        project.close_sequence();
    }
    project.sequences.retain(|s| s.id != id);
    let rm = |tracks: &mut Vec<crate::model::Track>| {
        for t in tracks {
            t.clips.retain(|c| !(c.kind == ClipKind::Sequence && c.sequence == id));
        }
    };
    rm(&mut project.tracks);
    if let Some(st) = &mut project.main_stash {
        rm(&mut st.tracks);
    }
    for s in &mut project.sequences {
        rm(&mut s.tracks);
    }
    project.tidy();
}

// ---------- files on disk ----------

// ponytail: duplicated from app.rs's private MEDIA_EXTS split by kind - keep in sync by hand.
const VIDEO_EXTS: &[&str] =
    &["mp4", "mov", "mkv", "webm", "avi", "m4v", "wmv", "ts", "m2ts", "mts", "flv", "3gp", "mpg", "mpeg", "gif"];
const AUDIO_EXTS: &[&str] = &["mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "wma"];
const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "bmp", "webp", "tif", "tiff", "avif", "svg"];

/// 1 video, 2 audio, 3 image, 0 unknown - by extension only.
fn ext_class(path: &str) -> u8 {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    if VIDEO_EXTS.contains(&ext.as_str()) {
        1
    } else if AUDIO_EXTS.contains(&ext.as_str()) {
        2
    } else if IMAGE_EXTS.contains(&ext.as_str()) {
        3
    } else {
        0
    }
}

/// Search + kind chips against a bare path (recents and files on disk have no duration): the SFX/Music
/// chips can only mean "audio" there.
fn path_matches(path: &str, q: &str, kind: u8) -> bool {
    let class_ok = match kind {
        1 | 3 => ext_class(path) == kind,
        2 | 5 | 6 => ext_class(path) == 2,
        4 => false,
        _ => true,
    };
    // the file name only: matching the whole path made every file under C:\pop\ a hit for "pop"
    class_ok && (q.is_empty() || crate::paths::name(path).to_lowercase().contains(&q.to_lowercase()))
}

/// Same, plus the recent entry's own tags and colour label.
fn recent_matches(r: &RecentAsset, q: &str, kind: u8, label: u8) -> bool {
    if label != 0 && r.label != label {
        return false;
    }
    if !path_matches(&r.path, "", kind) {
        return false;
    }
    q.is_empty()
        || path_matches(&r.path, q, kind)
        || r.tags.iter().any(|t| t.to_lowercase().contains(&q.to_lowercase()))
}

fn recent_remove(settings: &mut Settings, resp: &mut LibraryResponse, path: &str) {
    settings.remove_recent(path);
    resp.settings_changed = true;
}

/// One level of a folder on disk: subfolders first, then media files. None = unreadable.
fn scan_dir(dir: &str) -> Option<Vec<(String, bool)>> {
    let mut v: Vec<(String, bool)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            #[cfg(target_os = "macos")]
            if crate::engine::folder_import::hidden(&e, &e.file_name().to_string_lossy()) {
                return None;
            }
            let p = e.path().to_string_lossy().into_owned();
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            (is_dir || ext_class(&p) != 0).then_some((p, is_dir))
        })
        .collect();
    // folders first, then files - a file explorer, not an alphabetical dump
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    Some(v)
}

fn kind_tag_for_class(c: u8) -> &'static str {
    match c {
        1 => "V",
        2 => "A",
        3 => "I",
        _ => "",
    }
}

/// ("file.mp4", "C:\dir") - pure string split on the last path separator.
/// Desktop, Downloads, Documents, Videos, Pictures, Music - the Media Browser's built-in roots, from
/// the known-folder API (so a OneDrive-redirected Documents resolves), else %USERPROFILE%\<name>.
/// Only the ones that exist; resolved once per run.
#[cfg(windows)]
fn known_folders() -> &'static [(&'static str, String)] {
    static DIRS: std::sync::OnceLock<Vec<(&'static str, String)>> = std::sync::OnceLock::new();
    DIRS.get_or_init(|| {
        use windows::Win32::UI::Shell::{self as sh, KNOWN_FOLDER_FLAG};
        let ids = [
            (sh::FOLDERID_Desktop, "Desktop"),
            (sh::FOLDERID_Downloads, "Downloads"),
            (sh::FOLDERID_Documents, "Documents"),
            (sh::FOLDERID_Videos, "Videos"),
            (sh::FOLDERID_Pictures, "Pictures"),
            (sh::FOLDERID_Music, "Music"),
        ];
        let home = std::env::var("USERPROFILE").unwrap_or_default();
        ids.iter()
            .filter_map(|(id, name)| {
                // SAFETY: plain Win32 call; the returned buffer is freed right after it is copied
                let known = unsafe {
                    sh::SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok().map(|p| {
                        let s = p.to_string().ok();
                        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _));
                        s
                    })
                };
                let path = known.flatten().unwrap_or_else(|| format!(r"{home}\{name}"));
                std::path::Path::new(&path).is_dir().then_some((*name, path))
            })
            .collect()
    })
}

#[cfg(target_os = "macos")]
fn known_folders() -> &'static [(&'static str, String)] {
    static DIRS: std::sync::OnceLock<Vec<(&'static str, String)>> = std::sync::OnceLock::new();
    DIRS.get_or_init(|| {
        let home = std::env::var("HOME").unwrap_or_default();
        // (their names on disk, whatever language Finder shows them in; Videos is "Movies")
        ["Desktop", "Downloads", "Documents", "Movies", "Pictures", "Music"]
            .into_iter()
            .map(|name| (name, format!("{home}/{name}")))
            .filter(|(_, p)| std::path::Path::new(p).is_dir())
            .collect()
    })
}

/// A folder's own name (its last path segment).
fn dir_name(p: &str) -> &str {
    p.rsplit(crate::paths::seps(p)).find(|s| !s.is_empty()).unwrap_or(p)
}

fn split_path(p: &str) -> (&str, &str) {
    match p.rfind(crate::paths::seps(p)) {
        Some(i) => (&p[i + 1..], &p[..i]),
        None => (p, ""),
    }
}

// ---------- pictures ----------

/// Lay `items` out as a grid of tiles, wrapping every time `tile_w` more would not fit the pane.
/// `horizontal_wrapped` cannot do this for tiles: a tile is a drag source whose size is not known until
/// after its contents are drawn, so the wrap test always says the row still has room and a gallery grows
/// one row deep, sideways, forever. Compute the columns instead.
fn tile_grid<T>(ui: &mut egui::Ui, indent: f32, items: &[T], tile_w: f32, mut draw: impl FnMut(&mut egui::Ui, &T)) {
    if items.is_empty() {
        return;
    }
    let spacing = ui.spacing().item_spacing.x;
    let cols = ((ui.available_width() - indent + spacing) / (tile_w + spacing)).floor().max(1.0) as usize;
    for row in items.chunks(cols) {
        ui.horizontal(|ui| {
            ui.add_space(indent);
            for item in row {
                draw(ui, item);
            }
        });
    }
}

/// What fills a picture box.
#[derive(PartialEq, Debug)]
enum Art {
    /// A cached picture (asset thumbnail, effect catalogue card) fitted into the box.
    Image(egui::TextureId, [u32; 2]),
    /// Nothing to photograph (or nothing cached yet): a painted icon.
    Icon(Glyph),
}

/// The picture of a media file `h` px tall: its cached thumbnail, or the painted fallback for its kind.
/// Asking for a thumbnail is what queues the decode - callers only ask for rows/tiles inside the
/// viewport (`row_art`, `asset_tile`, `file_tile`), so a 500-clip folder queues what you look at.
fn file_art(ui: &egui::Ui, thumbs: &mut Option<&mut ThumbCache>, path: &str, h: u32) -> Art {
    // audio (class 2) tries too: a file with embedded cover art decodes one via the same pipeline as
    // any other video stream; one with none just memoises a permanent (cheap) miss like any bad file
    if matches!(ext_class(path), 1 | 2 | 3) {
        if let Some((tex, size)) = thumbs.as_deref_mut().and_then(|c| c.texture(ui.ctx(), path, 0.0, h)) {
            if size[1] > 0 {
                return Art::Image(tex, size);
            }
        }
    }
    Art::Icon(fallback_glyph(ext_class(path)))
}

/// The painted stand-in for a file with no thumbnail: a speaker for audio, a film strip for video, a
/// camera for stills, a stack of sheets for everything else.
fn fallback_glyph(class: u8) -> Glyph {
    match class {
        1 => Glyph::FilmStrip,
        2 => Glyph::SpeakerOn,
        3 => Glyph::Camera,
        _ => Glyph::Layers,
    }
}

/// Paint `art` inside `rect` on the panel fill. The box is drawn even when empty, so names line up.
fn paint_art(ui: &egui::Ui, rect: egui::Rect, art: Art, palette: &Palette) {
    let p = ui.painter();
    if crate::theme::aero() {
        // ws:simplicity: a glassy, outlined frame behind every thumbnail and icon
        crate::theme::gloss(p, rect, 4.0, palette.header, false);
    } else {
        p.rect_filled(rect, 2.0, palette.panel);
    }
    match art {
        Art::Image(tex, [w, h]) if h > 0 => {
            let k = (rect.width() / w as f32).min(rect.height() / h as f32);
            p.image(
                tex,
                egui::Rect::from_center_size(rect.center(), egui::vec2(w as f32 * k, h as f32 * k)),
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        // ws:simplicity (change 213): a real-looking colour icon where there is one
        Art::Icon(g) => match crate::ui::color_icons::Kind::for_glyph(g) {
            Some(k) => crate::ui::color_icons::paint(p, rect.shrink(rect.height() * 0.12), k),
            None => draw_glyph(p, rect, g, palette.text_dim),
        },
        _ => {}
    }
}

/// The picture in front of a file row, `h` points tall (16:9 box, so every row lines up). The rect is
/// allocated FIRST: a row scrolled out of the viewport paints its glyph without ever asking the cache,
/// so scrolling a long bin decodes only what is on screen (viewport culling).
fn row_art(ui: &mut egui::Ui, thumbs: &mut Option<&mut ThumbCache>, path: &str, palette: &Palette, h: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(h * 16.0 / 9.0, h), egui::Sense::hover());
    let art = if ui.is_rect_visible(rect) {
        file_art(ui, thumbs, path, (h * 2.0) as u32)
    } else {
        Art::Icon(fallback_glyph(ext_class(path)))
    };
    paint_art(ui, rect, art, palette);
}

/// Same gate for a gallery tile, whose rect is only known after it is drawn: estimate it from the
/// cursor (the tile's own top-left) padded by one row height, so a tile straddling the fold still
/// gets its picture and one fully past it does not decode.
fn tile_visible(ui: &egui::Ui, w: f32, zoom: f32) -> bool {
    let pad = ROW_H * zoom;
    let est = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(w, w * 0.56 + pad)).expand2(egui::vec2(0.0, pad));
    ui.is_rect_visible(est)
}

/// Is the row about to be laid out at the cursor inside the viewport? (gates per-row stat calls)
fn row_visible(ui: &egui::Ui, h: f32) -> bool {
    ui.is_rect_visible(egui::Rect::from_min_size(ui.cursor().min, egui::vec2(1.0, h)))
}

/// Gallery cell width and row thumbnail height at zoom 1.
const TILE: f32 = 108.0;
const ROW_H: f32 = 18.0;
const ZOOM_MIN: f32 = 0.6;
const ZOOM_MAX: f32 = 3.0;

// ---------- shared widgets ----------

/// A filled dot in the label's colour - painted, because ● is tofu in half the shipped fonts.
fn dot(ui: &mut egui::Ui, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 12.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

/// "Label ▸" submenu over the project's own labels; returns the pick ("Edit labels…" included).
fn label_menu(ui: &mut egui::Ui, current: u8, labels: &Labels, palette: &Palette) -> Option<LabelPick> {
    let mut picked = None;
    menu::sub(ui, Some(Glyph::Swatch), "Label", |ui| {
        if ui.selectable_label(current == 0, "None").clicked() {
            picked = Some(LabelPick::Set(0));
            ui.close();
        }
        for i in 1..=labels.len() as u8 {
            let r = ui.horizontal(|ui| {
                dot(ui, lbl_color(labels, i, palette));
                ui.selectable_label(current == i, lbl_name(labels, i)).clicked()
            });
            if r.inner {
                picked = Some(LabelPick::Set(i));
                ui.close();
            }
        }
        ui.separator();
        if menu::row(ui, None, "Edit labels…", "").clicked() {
            picked = Some(LabelPick::Edit);
        }
    });
    picked
}

/// Colour of a label index using the project's palette (falls back to the built-in colours).
fn lbl_color(labels: &Labels, idx: u8, palette: &Palette) -> egui::Color32 {
    match labels.get(idx.wrapping_sub(1) as usize) {
        Some((_, [r, g, b])) if idx > 0 => egui::Color32::from_rgb(*r, *g, *b),
        _ => label_color(idx, palette),
    }
}

/// Name of a label index in the project's palette.
fn lbl_name(labels: &Labels, idx: u8) -> &str {
    match labels.get(idx.wrapping_sub(1) as usize) {
        Some((n, _)) if idx > 0 => n.as_str(),
        _ => "None",
    }
}

/// One list row: a drag source with a click-sensing overlay (select / double-click / context menu) and
/// an optional action button on the right. Returns (row response, button clicked).
fn row(
    ui: &mut egui::Ui,
    id: egui::Id,
    payload: impl std::any::Any + Send + Sync,
    selected: bool,
    button: Option<&str>,
    contents: impl FnOnce(&mut egui::Ui),
) -> (egui::Response, bool) {
    ui.horizontal(|ui| {
        // Width of the trailing button (+ spacing) so the row content stops before it.
        let reserve = button.map_or(0.0, |b| {
            let font = egui::TextStyle::Button.resolve(ui.style());
            ui.painter().layout_no_wrap(b.to_owned(), font, egui::Color32::PLACEHOLDER).size().x
                + ui.spacing().button_padding.x * 2.0
                + ui.spacing().item_spacing.x
        });
        let content_right = ui.max_rect().right() - reserve;
        let src = crate::ui::drag_source(ui, id, payload, |ui| {
            // Hard-cap the row: an over-wide row widens the parent's max_rect, so every later row would
            // grow too, and long labels must truncate at the pane edge instead of pushing the button out.
            ui.set_max_width((content_right - ui.max_rect().left()).max(0.0));
            // Truncated labels still keep an ellipsis-wide minimum, so a row of them can overrun the cap
            // anyway: clip so the spill is never painted over the button.
            ui.set_clip_rect(ui.clip_rect().intersect(egui::Rect::everything_left_of(content_right)));
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            // a selectable label senses clicks itself and eats the row's double-click (it selects a word)
            ui.style_mut().interaction.selectable_labels = false;
            let bg = ui.painter().add(egui::Shape::Noop);
            ui.horizontal(|ui| {
                contents(ui);
                // fill the row without `add_space`, which would add an item spacing past the right edge
                ui.expand_to_include_x(ui.max_rect().right());
            });
            let rect = ui.min_rect();
            let v = ui.visuals();
            let fill = if selected {
                v.selection.bg_fill.gamma_multiply(0.35)
            } else if ui.rect_contains_pointer(rect) {
                v.widgets.hovered.weak_bg_fill
            } else {
                egui::Color32::TRANSPARENT
            };
            if crate::theme::aero() {
                // ws:simplicity: selected and hovered rows are glossy and outlined; resting rows get a
                // faint hairline under them so each one reads as its own line
                let shapes = if selected {
                    crate::theme::gloss_shapes(rect, 5.0, crate::theme::AERO_SELECT, false)
                } else if ui.rect_contains_pointer(rect) {
                    crate::theme::gloss_shapes(rect, 5.0, v.widgets.hovered.weak_bg_fill, false)
                } else {
                    let line = v.widgets.noninteractive.bg_stroke.color.gamma_multiply(0.5);
                    vec![egui::Shape::line_segment([rect.left_bottom(), rect.right_bottom()], egui::Stroke::new(1.0, line))]
                };
                ui.painter().set(bg, egui::Shape::Vec(shapes));
            } else {
                ui.painter().set(bg, egui::Shape::rect_filled(rect, 2.0, fill));
            }
        });
        // drag_source senses click_and_drag on one widget, so clicks, double-clicks, right-clicks and
        // drags all come off this response - no second click-sensing overlay to register.
        let r = src;
        // Put the button in the reserved slot rather than after the contents: the contents can be wider
        // than their cap, and appending would then push the button off the pane edge.
        let clicked = button.is_some_and(|b| {
            let gap = ui.spacing().item_spacing.x;
            let slot = egui::Rect::from_min_size(
                egui::pos2(content_right + gap, r.rect.top()),
                egui::vec2(reserve - gap, r.rect.height()),
            );
            let br = ui.put(slot, egui::Button::new(b).small());
            #[cfg(test)]
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("row_btn_right"), br.rect.right()));
            br.clicked()
        });
        (r, clicked)
    })
    .inner
}

/// Gallery cell: a picture box with the kind tag in its corner and the name under it. Shared by the
/// asset gallery and the reuse sections; the caller decides what the click means. An optional trailing
/// button on the name line reserves its own width first - the gallery analog of `row()`'s reserved
/// button slot - so a long name truncates before it instead of pushing it past the tile's right edge.
/// Returns (tile response, button clicked).
#[allow(clippy::too_many_arguments)]
fn tile(
    ui: &mut egui::Ui,
    id: egui::Id,
    payload: impl std::any::Any + Send + Sync,
    selected: bool,
    tag: &str,
    name: &str,
    tint: egui::Color32,
    palette: &Palette,
    art: Art,
    w: f32,
    button: Option<&str>,
) -> (egui::Response, bool) {
    // Width of the trailing button (+ spacing) so the name line stops before it (see `row()`).
    let reserve = button.map_or(0.0, |b| {
        let font = egui::TextStyle::Button.resolve(ui.style());
        ui.painter().layout_no_wrap(b.to_owned(), font, egui::Color32::PLACEHOLDER).size().x
            + ui.spacing().button_padding.x * 2.0
            + ui.spacing().item_spacing.x
    });
    let mut name_rect = egui::Rect::NOTHING;
    let src = crate::ui::drag_source(ui, id, payload, |ui| {
        ui.set_max_width(w);
        ui.vertical(|ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(w, w * 0.56), egui::Sense::hover());
            paint_art(ui, rect, art, palette);
            ui.painter().text(
                rect.left_bottom() + egui::vec2(3.0, -3.0),
                egui::Align2::LEFT_BOTTOM,
                tag,
                egui::TextStyle::Small.resolve(ui.style()),
                palette.text_dim,
            );
            name_rect = ui
                .horizontal(|ui| {
                    ui.set_max_width((w - reserve).max(0.0));
                    let name = RichText::new(name).color(tint);
                    ui.add(egui::Label::new(if selected { name.strong() } else { name }).truncate());
                })
                .response
                .rect;
        });
    });
    let r = src;
    if crate::theme::aero() {
        // ws:simplicity: a clear outline round every item (thicker and accent-coloured when selected or
        // under the pointer) so each one reads as its own card
        let (wd, c) = match (selected, r.hovered()) {
            (true, _) => (2.0, palette.selection),
            (false, true) => (1.5, palette.accent),
            _ => (1.0, palette.border),
        };
        ui.painter().rect_stroke(r.rect.expand(2.0), 6.0, egui::Stroke::new(wd, c), egui::StrokeKind::Inside);
    } else if selected {
        ui.painter().rect_stroke(r.rect, 2.0, egui::Stroke::new(1.0, palette.selection), egui::StrokeKind::Inside);
    }
    // Put the button in the reserved slot on the name line, same reason as `row()`: appending it after
    // the name could push it past the tile's own right edge instead of stopping at it.
    let clicked = button.is_some_and(|b| {
        let gap = ui.spacing().item_spacing.x;
        let slot = egui::Rect::from_min_size(
            egui::pos2(name_rect.right() + gap, name_rect.top()),
            egui::vec2((reserve - gap).max(0.0), name_rect.height()),
        );
        let br = ui.put(slot, egui::Button::new(b).small());
        #[cfg(test)]
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("tile_btn_right"), br.rect.right()));
        br.clicked()
    });
    (r, clicked)
}

/// TextEdit for inline renames; Some(text) once editing finishes with a non-empty name.
pub(crate) fn inline_edit(ui: &mut egui::Ui, buf: &mut String) -> Option<String> {
    let r = ui.add(egui::TextEdit::singleline(buf).desired_width(120.0));
    // Read the flag before touching focus: request_focus() makes has_focus() true, and lost_focus() is
    // `had_focus_last_frame && !has_focus` - asking for focus first would make it permanently false.
    if r.lost_focus() {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            return Some(String::new()); // cancel
        }
        return Some(buf.trim().to_string()); // empty = cancel, caller decides
    }
    if !r.has_focus() {
        r.request_focus();
    }
    None
}

/// Duration cell of an asset - "Loading…" while its import probe is still out (see engine::import).
fn dur_cell(a: &crate::model::Asset) -> String {
    if crate::engine::import::is_probing(&a.path) {
        "Loading…".to_string()
    } else {
        duration_text(a.duration)
    }
}

// ---------- the browser ----------

#[allow(clippy::too_many_arguments)]
/// ws:forum-ui: "N files missing" with Relink… beside it, above the list, while any item's file is
/// gone (`LibraryState.offline`, scanned off the frame by the app). Nothing at all while healthy.
fn health_line(ui: &mut egui::Ui, state: &LibraryState, project: &Project, resp: &mut LibraryResponse) {
    let Some(text) = health_text(state.offline.len()) else { return };
    ui.horizontal(|ui| {
        ui.colored_label(ui.visuals().warn_fg_color, text)
            .on_hover_text("These items' files were moved, renamed or deleted: their clips show as offline and cannot export");
        if ui.small_button("Relink…").on_hover_text("Pick the folder the files are in now").clicked() {
            resp.relink = project.assets.iter().map(|a| a.id).filter(|id| state.offline.contains(id)).collect();
        }
    });
}

/// The health line's text for `missing` offline items (None = healthy, no line).
fn health_text(missing: usize) -> Option<String> {
    match missing {
        0 => None,
        1 => Some("1 file missing".into()),
        n => Some(format!("{n} files missing")),
    }
}

fn browser(
    ui: &mut egui::Ui,
    state: &mut LibraryState,
    project: &mut Project,
    settings: &mut Settings,
    thumbs: &mut Option<&mut ThumbCache>,
    labels: &Labels,
    palette: &Palette,
    ytdlp: bool,
    resp: &mut LibraryResponse,
    undo: &mut dyn FnMut(&Project),
) {
    let mut ops: Vec<LibOp> = Vec::new();
    let mut op_start = false; // true when this frame starts an undo-worthy gesture
    let imported = state.tab == 0;
    if imported && !project.linked_bins.is_empty() {
        // the watcher wakes this context when a linked folder changes; a compare when nothing did
        state.linked.set_ctx(ui.ctx());
        state.linked.set_roots(project.linked_bins.iter().map(|b| b.path.as_str()));
    }
    let mut columns_changed = false;
    header(ui, state, settings, labels, palette, resp, &mut columns_changed);
    // ---- ws:forum-ui: the project's health, only while something needs fixing ----
    if imported {
        health_line(ui, state, project, resp);
    }

    // ponytail: both walk every clip / plan item per frame. Upgrade: cache them behind a generation
    // counter bumped by App::after_edit() if a big project ever shows it.
    let used = project.used_assets();
    let planned = project.plan_assets();
    // a search or a filter chip flattens "Project" into its hits, the way an explorer shows search results
    let flat = !state.search.is_empty() || state.kind_filter != 0 || state.label_filter != 0 || state.unused_only;
    // "Project" flattens above instead of showing its tree, but "Browse" doesn't - open its Recent/
    // linked-folder branches down to whatever the search box currently matches.
    sync_search_expand(state, project, settings);

    let mut rows: Vec<(Pick, egui::Rect)> = Vec::new();
    let mut click: Option<(Pick, bool, bool)> = None;
    let mut rec: Option<RecOp> = None;
    // Add to Timeline, under the list: always there once there is media, so a click on a row never moves the rows
    let foot = if imported && !project.assets.is_empty() { add_row(ui, state, resp) } else { 0.0 };
    // the empty area's click / right-click, registered BEFORE the list: egui hit-tests the widget added
    // last, so every row, folder and button drawn below sits on top of it and only bare space reaches it
    let mut area = ui.available_rect_before_wrap();
    area.max.y -= foot;
    let bg = ui.interact(area, ui.id().with("lib_empty_area"), egui::Sense::click());
    // no drag-to-scroll: a drag across the list is a rubber band or a drag-and-drop, never a scroll
    let source = egui::scroll_area::ScrollSource { drag: false, ..Default::default() };
    let list = egui::ScrollArea::vertical().max_height(area.height()).auto_shrink(false).scroll_source(source);
    list.show(ui, |ui| {
        zoom_scroll(ui, state);
        if imported && state.view == 0 && !project.assets.is_empty() {
            columns_changed |= sort_header(ui, state, settings);
        }
        // filtered + sorted assets; the tree hangs each of them under its own folder
        let mut order: Vec<usize> = (0..project.assets.len())
            .filter(|&i| {
                let a = &project.assets[i];
                // the folder chosen in the tree only narrows a search - the tree itself shows every folder
                (!flat || folder_ok(state.folder.as_deref(), &a.folder))
                    // feat/reference-clips: a reference is also found by what is said in it
                    && (matches_search(a, &state.search) || quote_matches(project, a.id, &state.search))
                    && matches_kind(a.kind, a.duration, state.kind_filter)
                    && (state.label_filter == 0 || a.label == state.label_filter)
                    // same predicate as "Remove unused": moodboard assets are not unused
                    && (!state.unused_only || !(used.contains(&a.id) || planned.contains(&a.id)))
            })
            .collect();
        match state.sort {
            1 => order.sort_by(|&x, &y| project.assets[x].duration.total_cmp(&project.assets[y].duration)),
            2 => order.sort_by_key(|&i| kind_rank(project.assets[i].kind)),
            3 => order.sort_by_key(|&i| std::cmp::Reverse(project.assets[i].id)),
            // ws:parity-editing: oldest first; a file not read yet (or with no date) goes last
            4 | 5 => {
                let created = state.sort == 4;
                let key = |i: usize| {
                    crate::engine::media_dates::dates(&project.assets[i].path)
                        .and_then(|d| if created { d.created } else { d.recorded })
                        .unwrap_or(i64::MAX)
                };
                let keys: std::collections::HashMap<usize, i64> = order.iter().map(|&i| (i, key(i))).collect();
                order.sort_by_key(|i| keys[i]);
                if keys.values().any(|k| *k == i64::MAX) {
                    // dates still being read on the worker: look again shortly (stops once all are in)
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
                }
            }
            // natural order ("take2" before "take10"), as a folder import files them
            _ => {
                // lower-case each name once, not twice per comparison
                let keys: std::collections::HashMap<usize, String> =
                    order.iter().map(|&i| (i, project.assets[i].name().to_lowercase())).collect();
                order.sort_by(|x, y| crate::engine::folder_import::natural_cmp(&keys[x], &keys[y]));
            }
        }
        {
            let mut tree = Tree {
                state: &mut *state,
                project: &*project,
                settings: &*settings,
                used: &used,
                labels,
                palette,
                thumbs: &mut *thumbs,
                resp: &mut *resp,
                ops: &mut ops,
                op_start: &mut op_start,
                rows: &mut rows,
                click: &mut click,
                rec: &mut rec,
                subs: Default::default(),
                files: Default::default(),
                asset_paths: None,
                linked_rows: false,
            };
            if imported {
                tree.imported(ui, &order, flat);
            } else {
                tree.global(ui);
            }
        }
        if let Some((pick, ctrl, shift)) = click.take() {
            apply_click(state, &rows, &pick, ctrl, shift);
        }
        // what Up/Down walk next frame: the asset rows in draw order
        state.visible =
            rows.iter().filter_map(|(p, _)| if let Pick::Asset(id) = p { Some(*id) } else { None }).collect();
        state.all = rows.iter().map(|(p, _)| p.clone()).collect();
        if imported && project.assets.is_empty() && project.linked_bins.is_empty() {
            empty_state(ui, palette, resp);
        }
        if imported {
            // the project's own reusable items, listed as more files rather than a section below
            reuse_ui(ui, state.view, state.kind_filter, state.zoom, project, settings, palette, resp);
        }
        band_select(ui, state, &rows, palette);
    });
    // clicking bare space drops the selection (and the folder the tree had narrowed to)
    if bg.clicked() {
        state.clear_sel();
        state.folder = None;
    }
    let mut link = false;
    menu::context(&bg, |ui| {
        // counted only while the menu is open, from the walks the list already did
        let unused = project.assets.iter().filter(|a| !used.contains(&a.id) && !planned.contains(&a.id)).count();
        let ctx = EmptyMenu { ytdlp, unused, link: &mut link, columns_changed: &mut columns_changed };
        empty_menu(ui, state, settings, resp, &mut ops, &mut op_start, ctx);
    });
    info_window(ui.ctx(), state, project, settings, labels, palette, resp, &mut ops, &mut op_start);
    if link {
        if let Some(p) = rfd::FileDialog::new().pick_folder() {
            ops.push(LibOp::LinkFolder(p.to_string_lossy().into_owned()));
            op_start = true;
            resp.show_browser = true; // a linked folder is browsed from the Media Browser - show it
        }
    }
    resp.settings_changed |= columns_changed;
    match rec {
        Some(RecOp::Pin(path)) => {
            if let Some(r) = settings.recent_assets.iter_mut().find(|r| r.path == path) {
                r.pinned = !r.pinned;
            }
            settings.sort_recent();
            resp.settings_changed = true;
        }
        Some(RecOp::Label(path, l)) => {
            if let Some(r) = settings.recent_assets.iter_mut().find(|r| r.path == path) {
                r.label = l;
            }
            resp.settings_changed = true;
        }
        Some(RecOp::Remove(path)) => recent_remove(settings, resp, &path),
        None => {}
    }

    // apply project mutations with a single undo per gesture (text fields snapshot on focus, one frame
    // before the first keystroke, so the snapshot is taken even when no op lands this frame)
    if op_start {
        undo(project);
    }
    if !ops.is_empty() {
        for op in ops {
            match op {
                LibOp::AssetLabel(id, l) => {
                    if let Some(a) = project.asset_mut(id) {
                        a.label = l;
                    }
                }
                LibOp::AssetFolder(id, f) => {
                    if let Some(a) = project.asset_mut(id) {
                        a.folder = f;
                    }
                }
                LibOp::AssetName(id, n) => {
                    // "" or the file's own name = back to the default
                    let own = project.asset(id).map(|a| a.name()).unwrap_or_default();
                    if n.is_empty() || n == own {
                        project.asset_names.remove(&id);
                    } else {
                        project.asset_names.insert(id, n);
                    }
                }
                LibOp::AssetDesc(id, d) => {
                    if let Some(a) = project.asset_mut(id) {
                        a.description = d;
                    }
                }
                LibOp::AssetTags(id, t) => {
                    if let Some(a) = project.asset_mut(id) {
                        a.tags = t;
                    }
                }
                LibOp::FolderNew(name) => {
                    project.add_folder(&name);
                }
                LibOp::FolderRename(old, new) => rename_folder(project, &old, &new),
                LibOp::FolderDelete(name) => {
                    project.remove_folder(&name);
                    if state
                        .folder
                        .as_deref()
                        .is_some_and(|f| !folder_ok(Some(""), f) && !project.folder_names().iter().any(|n| n == f))
                    {
                        state.folder = None;
                    }
                }
                LibOp::LinkFolder(p) => {
                    if !project.linked_folders.contains(&p) {
                        project.linked_folders.push(p);
                    }
                }
                LibOp::UnlinkFolder(p) => {
                    project.linked_folders.retain(|f| *f != p);
                    state.dirs.retain(|(f, _)| !f.starts_with(&p));
                }
                LibOp::UnlinkBin(bin) => {
                    project.unlink_bin(&bin);
                }
                LibOp::RelinkBin(bin, path) => {
                    if let Some(old) = project.linked_bin_dir(&bin) {
                        state.linked.forget(&old);
                    }
                    project.relink_bin(&bin, &path);
                }
                LibOp::SeqNew => {
                    let n = project.sequences.len() + 1;
                    let (w, h, fps) = (project.width, project.height, project.fps);
                    project.new_sequence(format!("Sequence {n}"), w, h, fps);
                }
                LibOp::SeqRename(id, name) => {
                    if let Some(s) = project.sequence_mut(id) {
                        s.name = name;
                    }
                }
                LibOp::SeqDelete(id) => {
                    resp.deleted_sequence = project.sequences.iter().find(|s| s.id == id).map(|s| s.name.clone());
                    delete_sequence(project, id);
                }
                LibOp::RemoveUnused => {
                    let n = project.remove_unused_assets();
                    if n > 0 {
                        resp.removed_unused = Some(n);
                    }
                }
                // ---- ws:media-library ----
                LibOp::SmartBinSave(b) => {
                    project.smart_bins.retain(|x| x.name != b.name); // re-saving a name replaces it
                    project.smart_bins.push(b);
                }
                LibOp::SmartBinDelete(i) => {
                    if i < project.smart_bins.len() {
                        project.smart_bins.remove(i);
                    }
                }
            }
        }
        resp.edited = true;
    }
}

/// The pane's bottom row: Enter over the list, as a button, and its twin for the end of the timeline (the second
/// clip of a project: at the playhead it would lie on top of the first). A sequence picked on its own is nested. Returns the
/// height it takes.
fn add_row(ui: &mut egui::Ui, state: &LibraryState, resp: &mut LibraryResponse) -> f32 {
    let h = ui.spacing().interact_size.y + 8.0;
    let mut rect = ui.available_rect_before_wrap();
    rect.min.y = rect.max.y - h;
    let (ids, seq) = (nav_targets(state), state.sel_seqs.first().copied());
    let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
    bar.add_space(4.0);
    let tip = format!("Place it at the playhead ({})", crate::hotkeys::words("Enter"));
    let r = bar.add_enabled(!ids.is_empty() || seq.is_some(), egui::Button::new("Add to Timeline"));
    #[cfg(test)]
    bar.ctx().data_mut(|d| d.insert_temp(egui::Id::new("lib_add_row"), r.rect));
    let none = "Select media in the Library first";
    let (add, append) = (r.on_hover_text(tip).on_disabled_hover_text(none).clicked(), {
        let r = bar.add_enabled(!ids.is_empty(), egui::Button::new("Append"));
        r.on_hover_text("Place it after the last clip").on_disabled_hover_text(none).clicked()
    });
    if add && ids.is_empty() {
        resp.add_sequence = seq;
    } else if add || append {
        resp.add_to_timeline = ids;
        resp.place = if append { PlaceAt::End } else { PlaceAt::Playhead };
    }
    h
}

// ---- ws:media-library ----

fn column_title(c: &str) -> &'static str {
    match c {
        "kind" => "Kind",
        "duration" => "Duration",
        "fps" => "Fps",
        "size" => "Size",
        "label" => "Label",
        "tags" => "Tags",
        "proxy" => "Proxy",
        _ => "?",
    }
}

/// Clickable column headers over the list: Name / Kind / Duration drive `state.sort`; the other
/// configured columns are plain captions. Right-click = the column checkboxes + Sort by. True when the
/// columns changed (settings.json needs saving).
fn sort_header(ui: &mut egui::Ui, state: &mut LibraryState, settings: &mut Settings) -> bool {
    // the whole strip answers the right-click; registered first so the captions keep their own clicks
    let strip =
        egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), ui.spacing().interact_size.y));
    let mut r = ui.interact(strip, ui.id().with("lib_col_header"), egui::Sense::click());
    ui.horizontal(|ui| {
        ui.add_space(indent(0) + ARROW);
        r = r.union(header_cell(ui, state, "Name", Some(0)));
        for c in &settings.library_columns {
            let sort = match c.as_str() {
                "kind" => Some(2),
                "duration" => Some(1),
                _ => None,
            };
            r = r.union(header_cell(ui, state, column_title(c), sort));
        }
    });
    let mut changed = false;
    menu::context(&r, |ui| {
        columns_items(ui, settings, &mut changed);
        ui.separator();
        ui.weak("Sort by");
        sort_items(ui, state);
    });
    changed
}

/// One column caption: a sort toggle when `sort` names a sort key, else a plain caption.
fn header_cell(ui: &mut egui::Ui, state: &mut LibraryState, label: &str, sort: Option<u8>) -> egui::Response {
    let Some(s) = sort else { return ui.weak(RichText::new(label).small()) };
    let r = ui.selectable_label(state.sort == s, RichText::new(label).small()).on_hover_text("Sort by this");
    if r.clicked() {
        state.sort = s;
    }
    r
}

/// The Sort by radios (View ▾, the empty area's Sort ▸, the column header's right-click).
fn sort_items(ui: &mut egui::Ui, state: &mut LibraryState) {
    const TIPS: [&str; 6] = [
        "By name, numbers in order (take2 before take10)",
        "Shortest first",
        "Video, audio, images, then the rest",
        "Most recently imported first",
        concat!("When the file was created on ", crate::paths::per_os!("this PC", "this Mac"), ", oldest first"),
        "When it was filmed or photographed (the camera's date in the file, else its modified date), oldest first",
    ];
    for (i, n) in ["Name", "Duration", "Kind", "Recent", "Date Created", "Date Recorded"].iter().enumerate() {
        ui.radio_value(&mut state.sort, i as u8, *n).on_hover_text(TIPS[i]);
    }
}

/// A checkbox per list column (View ▾ Columns, the empty area's Columns ▸, the column header).
fn columns_items(ui: &mut egui::Ui, settings: &mut Settings, changed: &mut bool) {
    for c in COLUMNS {
        let mut on = settings.library_columns.iter().any(|x| x == c);
        if ui.checkbox(&mut on, column_title(c)).changed() {
            if on {
                settings.library_columns.push((*c).to_string());
            } else {
                settings.library_columns.retain(|x| x != c);
            }
            *changed = true;
        }
    }
}

/// A dashed drop target with a prompt - the Project view of a project with no media at all.
fn empty_state(ui: &mut egui::Ui, palette: &Palette, resp: &mut LibraryResponse) {
    // side by side, or under each other where the pane is too narrow for both
    let w = ui.available_width().max(80.0);
    let stacked = w < 262.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, if stacked { 140.0 } else { 100.0 }), egui::Sense::hover());
    let r = rect.shrink(8.0);
    let stroke = egui::Stroke::new(1.0, palette.text_dim);
    let corners = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    for w in corners.windows(2) {
        ui.painter().extend(egui::Shape::dashed_line(&[w[0], w[1]], stroke, 6.0, 4.0));
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::simple("Drop video, audio or images here".into(), font, palette.text_dim, r.width() - 12.0);
    job.halign = egui::Align::Center;
    let prompt = ui.painter().layout_job(job);
    let mid = r.center().y - if stacked { 34.0 } else { 14.0 };
    ui.painter().galley(egui::pos2(r.center().x, mid - prompt.size().y / 2.0), prompt, palette.text_dim);
    let at = if stacked { egui::vec2(0.0, 6.0) } else { egui::vec2(-62.0, 14.0) };
    ui.spacing_mut().button_padding.x = 6.0; // (two fit side by side in the narrowest pane that has them so)
    let slot = egui::Rect::from_center_size(r.center() + at, egui::vec2(116.0, ui.spacing().interact_size.y.max(22.0)));
    if ui.put(slot, egui::Button::new("Import media…").wrap_mode(egui::TextWrapMode::Extend)).clicked() {
        resp.import = true;
    }
    let slot = slot.translate(if stacked { egui::vec2(0.0, slot.height() + 6.0) } else { egui::vec2(124.0, 0.0) });
    if ui.put(slot, egui::Button::new("Import folder…").wrap_mode(egui::TextWrapMode::Extend)).on_hover_text("A folder becomes a bin").clicked() {
        resp.import_folder = true;
    }
}

/// Ctrl+Scroll (and pinch) over the list scales the thumbnails, like every asset browser.
fn zoom_scroll(ui: &egui::Ui, state: &mut LibraryState) {
    let hovering = ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| ui.clip_rect().contains(p));
    if !hovering {
        return;
    }
    // egui folds Ctrl+Scroll into zoom_delta and keeps it out of the scroll delta
    let z = ui.input(|i| i.zoom_delta());
    if (z - 1.0).abs() > 1e-4 {
        state.zoom = (state.zoom * z).clamp(ZOOM_MIN, ZOOM_MAX);
    }
}

// ---- ws:library-surface ----

/// The pane's one header row, in the panel fill so it never reads as content: search (fills what is
/// left) · Filter ▾ · View ▾ · + Import. In a pane too narrow for that, search and Filter ▾ are a second row.
#[allow(clippy::too_many_arguments)]
fn header(
    ui: &mut egui::Ui,
    state: &mut LibraryState,
    settings: &mut Settings,
    labels: &Labels,
    palette: &Palette,
    resp: &mut LibraryResponse,
    columns_changed: &mut bool,
) {
    egui::Frame::new().fill(crate::theme::strip(palette.panel)).inner_margin(egui::Margin::symmetric(4, 3)).show(ui, |ui| {
        // every filter in one menu; the button says how many are on
        let n_on = (state.kind_filter != 0) as u8 + (state.label_filter != 0) as u8 + state.unused_only as u8;
        let title = if n_on > 0 { format!("Filter ({n_on}) ▾") } else { "Filter ▾".into() };
        // right to left, so the button keeps its size and the search box takes the rest
        let search = |ui: &mut egui::Ui, state: &mut LibraryState| {
            let text = RichText::new(&title);
            let text = if n_on > 0 { text.color(crate::theme::accent_ink(palette.accent)).strong() } else { text };
            menu::button(ui, text, |ui| filter_menu(ui, state, labels, palette));
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| search_box(ui, state, palette));
        };
        let mut one_row = true;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let key = menu::shortcut(Action::ImportMedia);
                let tip = if key.is_empty() {
                    "Import media files".to_string()
                } else {
                    format!("Import media files ({key})")
                };
                // ws:simplicity (change 84): Import is the pane's one big main button
                if crate::ui::tools::primary_button(ui, palette, Glyph::ImportArrow, "Import").on_hover_text(tip).clicked() {
                    resp.import = true;
                }
                let tip = "Import a folder as a bin: its sub-folders become nested bins";
                // scoped to this Ui: the library can be drawn twice in one frame (two panes / pages), and a
                // global id made egui report "second use of widget ID" and share the button's state
                let b = icon_button(ui, palette, ui.id().with("lib-import-folder"), Glyph::Folder, tip, false);
                resp.folder_button = Some(b.rect);
                if b.clicked() {
                    resp.import_folder = true;
                }
                menu::button(ui, "View ▾", |ui| view_menu(ui, state, settings, columns_changed));
                let font = egui::TextStyle::Button.resolve(ui.style());
                let filter_w = ui.painter().layout_no_wrap(title.clone(), font, palette.text).size().x + 2.0 * ui.spacing().button_padding.x;
                one_row = ui.available_width() >= SEARCH_MIN + 4.0 + filter_w;
                if one_row {
                    search(ui, state);
                }
            });
        });
        if !one_row {
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    search(ui, state);
                },
            );
        }
    });
    filter_chips(ui, state, labels, palette);
    ui.separator();
}

/// What is narrowing the list, one chip each (its ✕ drops that one), and "Clear filter" for all of it.
/// Drawn only while something is on, so a filtered Library never looks like the whole project.
fn filter_chips(ui: &mut egui::Ui, state: &mut LibraryState, labels: &Labels, palette: &Palette) {
    if !filter_active(state) {
        return;
    }
    let chip = |ui: &mut egui::Ui, label: &str, tip: &str| -> bool {
        let text = RichText::new(format!("{label}  ✕")).small().color(palette.text);
        let b = egui::Button::new(text)
            .fill(palette.panel)
            .stroke(egui::Stroke::new(1.0, palette.accent))
            .corner_radius(8u8);
        ui.add(b).on_hover_text(tip).clicked()
    };
    #[cfg(test)]
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("lib_filter_chips"), true));
    let margin = egui::Margin { left: 4, right: 4, top: 0, bottom: 3 };
    egui::Frame::new().fill(crate::theme::strip(palette.panel)).inner_margin(margin).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 3.0);
            if state.kind_filter != 0 {
                let name = KIND_NAMES[state.kind_filter as usize % KIND_NAMES.len()];
                if chip(ui, name, "Kind filter") {
                    state.kind_filter = 0;
                }
            }
            if state.label_filter != 0 && chip(ui, lbl_name(labels, state.label_filter), "Label filter") {
                state.label_filter = 0;
            }
            if state.unused_only && chip(ui, "Unused only", "Only items no timeline uses") {
                state.unused_only = false;
            }
            let q = state.search.trim();
            if !q.is_empty() && chip(ui, &format!("\"{q}\""), "Search") {
                state.search.clear();
            }
            if ui.small_button("Clear filter").on_hover_text("Show everything").clicked() {
                state.clear_filters();
            }
        });
    });
}

/// The narrowest search box beside the buttons; with less room it gets a row of its own.
const SEARCH_MIN: f32 = 62.0;

/// The search field, as wide as the row allows: the magnifier and the clear ✕ sit inside its frame
/// (in its margins: the right one is there only with the ✕, so a narrow box still shows its hint).
fn search_box(ui: &mut egui::Ui, state: &mut LibraryState, palette: &Palette) {
    let margin = egui::Margin { left: 22, right: if state.search.is_empty() { 2 } else { 20 }, top: 2, bottom: 2 };
    // desired_width is the *text* width; the margins come on top
    let w = (ui.available_width() - f32::from(margin.left + margin.right)).max(24.0);
    let r = ui.add(egui::TextEdit::singleline(&mut state.search).hint_text("Search").margin(margin).desired_width(w));
    #[cfg(test)]
    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("lib_search_rect"), r.rect));
    let mag = egui::Rect::from_min_size(r.rect.left_top() + egui::vec2(3.0, 0.0), egui::vec2(18.0, r.rect.height()));
    draw_glyph(ui.painter(), mag, Glyph::Zoom, palette.text_dim);
    if !state.search.is_empty() {
        let x =
            egui::Rect::from_center_size(egui::pos2(r.rect.right() - 11.0, r.rect.center().y), egui::vec2(18.0, 18.0));
        let c = ui.interact(x, egui::Id::new("lib_clear_search"), egui::Sense::click()).on_hover_text("Clear search");
        draw_glyph(ui.painter(), x, Glyph::Cross, if c.hovered() { palette.text } else { palette.text_dim });
        if c.clicked() {
            state.search.clear();
        }
    }
}

/// Filter ▾: kind, label colour and "Unused only".
fn filter_menu(ui: &mut egui::Ui, state: &mut LibraryState, labels: &Labels, palette: &Palette) {
    ui.weak("Kind");
    for (i, n) in KIND_NAMES.iter().enumerate() {
        ui.radio_value(&mut state.kind_filter, i as u8, *n);
    }
    ui.separator();
    ui.weak("Label");
    ui.radio_value(&mut state.label_filter, 0, "Any");
    for i in 1..=labels.len() as u8 {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), 4.5, lbl_color(labels, i, palette));
            ui.radio_value(&mut state.label_filter, i, lbl_name(labels, i));
        });
    }
    ui.separator();
    ui.checkbox(&mut state.unused_only, "Unused only");
    if filter_active(state) && ui.button("Clear filter").clicked() {
        state.clear_filters();
    }
}

/// View ▾: List / Gallery, the thumbnail size, sort, and the list's columns.
fn view_menu(ui: &mut egui::Ui, state: &mut LibraryState, settings: &mut Settings, columns_changed: &mut bool) {
    ui.radio_value(&mut state.view, 0, "List");
    ui.radio_value(&mut state.view, 1, "Gallery");
    ui.horizontal(|ui| {
        ui.label("Size");
        if ui.small_button("−").clicked() {
            state.zoom = (state.zoom / 1.25).clamp(ZOOM_MIN, ZOOM_MAX);
        }
        if ui.small_button("+").clicked() {
            state.zoom = (state.zoom * 1.25).clamp(ZOOM_MIN, ZOOM_MAX);
        }
    });
    ui.separator();
    ui.weak("Sort by");
    sort_items(ui, state);
    if state.view == 0 {
        ui.separator();
        menu::sub(ui, None, "Columns", |ui| columns_items(ui, settings, columns_changed));
    }
}

/// What the empty-area menu needs besides the state it edits.
struct EmptyMenu<'a> {
    ytdlp: bool,
    /// Assets no clip, sequence or moodboard uses ("Remove unused (N)", hidden at 0).
    unused: usize,
    /// "Link folder…" was picked - its folder picker runs once the menu has closed.
    link: &'a mut bool,
    columns_changed: &'a mut bool,
}

/// Right-click on the list's bare space: every pane-level verb the header doesn't show. Rows come from
/// `ui::menu`, so an Action's label, icon and shortcut match the menu bar.
fn empty_menu(
    ui: &mut egui::Ui,
    state: &mut LibraryState,
    settings: &mut Settings,
    resp: &mut LibraryResponse,
    ops: &mut Vec<LibOp>,
    op_start: &mut bool,
    m: EmptyMenu,
) {
    let project_view = state.tab == 0;
    menu::action_item(ui, Action::ImportMedia);
    menu::action_item(ui, Action::ImportFolder);
    // only when yt-dlp is installed - the whole URL import is optional
    if m.ytdlp
        && menu::row(ui, Some(Glyph::ImportArrow), "Import from URL…", "")
            .on_hover_text("Download media from a link with yt-dlp")
            .clicked()
    {
        resp.import_url = true;
    }
    // ---- feat/reference-clips ----
    if menu::row(ui, Some(Glyph::Search), "Find a Reference", "")
        .on_hover_text("Find a quote, reaction GIF or scene to use as a reference clip")
        .clicked()
    {
        resp.find_reference = true;
    }
    ui.separator();
    if project_view {
        if menu::row(ui, Some(Glyph::Folder), "New folder", "").clicked() {
            state.new_folder = Some((state.folder.clone().unwrap_or_default(), String::new()));
        }
        if menu::row(ui, Some(Glyph::Sequence), "New sequence", "").clicked() {
            ops.push(LibOp::SeqNew);
            *op_start = true;
        }
        menu::action_item(ui, Action::AddAdjustment);
        // ---- ws:parity-formats ----
        menu::sub(ui, None, "Generate", |ui| {
            for k in crate::engine::synth::GenKind::ALL {
                if menu::row(ui, None, k.label(), "").on_hover_text(k.tooltip()).clicked() {
                    resp.generate = Some(k);
                }
            }
        });
        ui.separator();
        menu::sub(ui, None, "Sort", |ui| sort_items(ui, state));
        if state.view == 0 {
            menu::sub(ui, None, "Columns", |ui| columns_items(ui, settings, m.columns_changed));
        }
        ui.separator();
    }
    if menu::row(ui, Some(Glyph::Link), "Link folder…", "").on_hover_text("Browse a folder on disk from here").clicked()
    {
        *m.link = true;
    }
    if project_view {
        menu::action_item(ui, Action::ConsolidateMedia);
        // instant + Undo-toast (library_pane.rs), never confirmed: it's undoable. Hidden at 0.
        if m.unused > 0 && menu::row(ui, Some(Glyph::Cross), &format!("Remove unused ({})", m.unused), "").clicked() {
            ops.push(LibOp::RemoveUnused);
            *op_start = true;
        }
    } else if !settings.recent_assets.is_empty() && menu::row(ui, None, "Clear recent", "").clicked() {
        confirm::ask("Clear recent", CLEAR_RECENT, ConfirmAction::ClearRecent);
    }
    ui.separator();
    menu::action_item(ui, Action::OpenProject);
}

// ---------- right-click ▸ Info… ----------

/// kind · duration · W×H · fps · audio streams · subclip range.
fn format_line(a: &crate::model::Asset) -> String {
    let mut line = format!("{} · {}", asset_tag(a), dur_cell(a));
    if a.width > 0 {
        line.push_str(&format!(" · {}×{}", a.width, a.height));
    }
    if a.kind == ClipKind::Video && a.fps > 0.0 {
        line.push_str(&format!(" · {:.3} fps", a.fps));
    }
    if !a.audio_streams.is_empty() {
        line.push_str(&format!(" · {} audio", a.audio_streams.len()));
    }
    if let Some((s, e)) = a.range {
        line.push_str(&format!(" · subclip {}–{}", duration_text(s), duration_text(e)));
    }
    line
}

/// The Info… window (item right-click): an asset's format line, path and Relink, and the ONE place
/// its label, folder, description and tags are edited - or a recent file's tags. The Source monitor
/// is the picture; this is the paperwork.
#[allow(clippy::too_many_arguments)]
fn info_window(
    ctx: &egui::Context,
    state: &mut LibraryState,
    project: &Project,
    settings: &mut Settings,
    labels: &Labels,
    palette: &Palette,
    resp: &mut LibraryResponse,
    ops: &mut Vec<LibOp>,
    op_start: &mut bool,
) {
    let Some(pick) = state.info.clone() else { return };
    let title = match &pick {
        Pick::Asset(id) => project.asset(*id).map(|a| display_name(project, a)),
        Pick::Path(p) => Some(split_path(p).0.to_string()),
        Pick::Folder(_) | Pick::Seq(_) => None,
    };
    let Some(title) = title else {
        state.info = None; // the asset is gone (removed, undone)
        return;
    };
    let mut open = true;
    egui::Window::new(title)
        .id(egui::Id::new(("lib_info", format!("{pick:?}"))))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_pos(crate::ui::popup_open_pos(ctx))
        .show(ctx, |ui| {
            ui.set_width(300.0);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            match &pick {
                Pick::Asset(id) => asset_info(ui, state, project, *id, labels, palette, resp, ops, op_start),
                Pick::Path(p) => path_info(ui, state, settings, resp, p),
                Pick::Folder(_) | Pick::Seq(_) => {}
            }
        });
    crate::ui::esc_closes(ctx, &mut open);
    if !open {
        state.info = None;
    }
}

#[allow(clippy::too_many_arguments)]
fn asset_info(
    ui: &mut egui::Ui,
    state: &mut LibraryState,
    project: &Project,
    id: Id,
    labels: &Labels,
    palette: &Palette,
    resp: &mut LibraryResponse,
    ops: &mut Vec<LibOp>,
    op_start: &mut bool,
) {
    let Some(a) = project.asset(id) else { return };
    if state.tags_for != Some(a.id) {
        state.tags_for = Some(a.id);
        state.tags_buf = a.tags.join(", ");
    }
    ui.horizontal(|ui| {
        ui.weak(format_line(a));
        // ---- ws:parity-io ----
        if ui.small_button("Properties…").on_hover_text("Streams, codecs, colour and bitrate").clicked() {
            resp.properties = Some(a.id);
        }
    });
    ui.add(egui::Label::new(RichText::new(&a.path).weak().small()).truncate()).on_hover_text(&a.path);
    if state.offline.contains(&a.id) {
        ui.horizontal(|ui| {
            ui.colored_label(ui.visuals().warn_fg_color, "File not found");
            if ui.small_button("Relink…").clicked() {
                resp.relink.push(a.id);
            }
        });
    }
    ui.add_space(4.0);
    egui::Grid::new("lib_info_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
        ui.label("Label");
        ui.horizontal(|ui| {
            dot(ui, lbl_color(labels, a.label, palette));
            egui::ComboBox::from_id_salt("asset_label").selected_text(lbl_name(labels, a.label)).show_ui(ui, |ui| {
                let mut pick = |l: u8, ui: &mut egui::Ui| {
                    ops.push(LibOp::AssetLabel(a.id, l));
                    *op_start = true;
                    ui.close();
                };
                if ui.selectable_label(a.label == 0, "None").clicked() {
                    pick(0, ui);
                }
                for i in 1..=labels.len() as u8 {
                    let hit = ui.horizontal(|ui| {
                        dot(ui, lbl_color(labels, i, palette));
                        ui.selectable_label(a.label == i, lbl_name(labels, i)).clicked()
                    });
                    if hit.inner {
                        pick(i, ui);
                    }
                }
                ui.separator();
                if ui.button("Edit labels…").clicked() {
                    resp.edit_labels = true;
                    ui.close();
                }
            });
        });
        ui.end_row();
        ui.label("Folder");
        let folder_text = if a.folder.is_empty() { "Root" } else { a.folder.as_str() };
        egui::ComboBox::from_id_salt("asset_folder").selected_text(folder_text).show_ui(ui, |ui| {
            if ui.selectable_label(a.folder.is_empty(), "Root").clicked() {
                ops.push(LibOp::AssetFolder(a.id, String::new()));
                *op_start = true;
                ui.close();
            }
            for f in project.folder_names() {
                if ui.selectable_label(a.folder == f, &f).clicked() {
                    ops.push(LibOp::AssetFolder(a.id, f.clone()));
                    *op_start = true;
                    ui.close();
                }
            }
        });
        ui.end_row();
    });
    ui.add_space(4.0);
    let mut desc = a.description.clone();
    let r = ui.add(
        egui::TextEdit::multiline(&mut desc).desired_rows(3).desired_width(f32::INFINITY).hint_text("description"),
    );
    if r.changed() {
        ops.push(LibOp::AssetDesc(a.id, desc));
    }
    // Snapshot when the field is entered, not per keystroke: one undo entry per visit instead of one
    // per character (which used to evict the whole 200-entry stack while typing a paragraph).
    *op_start |= r.gained_focus();
    let r = ui.add(
        egui::TextEdit::singleline(&mut state.tags_buf)
            .desired_width(f32::INFINITY)
            .hint_text("tags, comma, separated"),
    );
    if r.changed() {
        ops.push(LibOp::AssetTags(a.id, split_tags(&state.tags_buf)));
    }
    *op_start |= r.gained_focus();
}

fn split_tags(s: &str) -> Vec<String> {
    s.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect()
}

/// Info… for a file that is not in the project: its path, an import button, and the tags it carries
/// as a recent file (the only place a file outside the project can keep any).
fn path_info(
    ui: &mut egui::Ui,
    state: &mut LibraryState,
    settings: &mut Settings,
    resp: &mut LibraryResponse,
    path: &str,
) {
    ui.weak(kind_tag_for_class(ext_class(path)));
    ui.add(egui::Label::new(RichText::new(path).weak().small()).truncate()).on_hover_text(path);
    if ui.button("Import to project").clicked() {
        resp.open_paths.push(PathBuf::from(path));
    }
    let Some(i) = settings.recent_assets.iter().position(|r| r.path.eq_ignore_ascii_case(path)) else { return };
    if state.recent_tags_for.as_deref() != Some(path) {
        state.recent_tags_for = Some(path.to_string());
        state.recent_tags_buf = settings.recent_assets[i].tags.join(", ");
    }
    let r = ui.add(
        egui::TextEdit::singleline(&mut state.recent_tags_buf)
            .desired_width(f32::INFINITY)
            .hint_text("tags, comma, separated"),
    );
    if r.changed() {
        settings.recent_assets[i].tags = split_tags(&state.recent_tags_buf);
        resp.settings_changed = true;
    }
}

// ---------- the file tree ----------

/// Indent of a row `depth` levels into the tree. Rows that hold no disclosure triangle (files, hints)
/// add `ARROW`, so their icon lines up with the folder icons beside them.
fn indent(depth: usize) -> f32 {
    4.0 + depth as f32 * 14.0
}

/// Width of the disclosure column.
const ARROW: f32 = 14.0;

/// The folder that directly contains `path`; "" for a top-level folder.
fn parent_of(path: &str) -> &str {
    match path.rfind('/') {
        Some(i) => &path[..i],
        None => "",
    }
}

/// Every project folder plus the parents only an asset implies ("A/B" with no "A" in `folders`), so no
/// branch of the tree hangs off a node that is never drawn.
fn folder_tree_names(project: &Project) -> Vec<String> {
    let mut names = project.folder_names();
    let mut implied: Vec<String> = Vec::new();
    for n in &names {
        let mut p = parent_of(n);
        while !p.is_empty() {
            implied.push(p.to_string());
            p = parent_of(p);
        }
    }
    names.append(&mut implied);
    names.sort();
    names.dedup();
    names
}

/// Tree key of a folder on disk (one place, so the tests build the same key).
fn dir_key(path: &str) -> String {
    format!("d:{path}")
}

/// Every directory between `root` and `dir` (both inclusive), each as its `dir_key` - the chain a search
/// match under `dir` needs opened so it draws without the user expanding each level by hand.
fn dir_ancestors(root: &str, dir: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut cur = dir.to_string();
    loop {
        keys.push(dir_key(&cur));
        if cur == root {
            break;
        }
        let parent = split_path(&cur).1;
        if parent.is_empty() {
            break; // malformed path - stop instead of looping forever
        }
        cur = parent.to_string();
    }
    keys
}

/// Auto-expands the Browse view's Recent group and linked-folder branches down to every file that
/// currently matches the search box (only ever opens - a folder with no match inside it is left exactly
/// as the user had it, open or closed), and restores whatever was open before the search the moment the
/// box goes back to empty. Reads `state.dirs`, the already-read directory cache, never a fresh scan - a
/// folder nobody has expanded yet can't surface a match here any more than it can draw one.
fn sync_search_expand(state: &mut LibraryState, project: &Project, settings: &Settings) {
    if state.search.is_empty() {
        if let Some(snapshot) = state.search_flipped.take() {
            state.flipped = snapshot;
        }
        state.search_opened.clear();
        return;
    }
    if state.search_flipped.is_none() {
        state.search_flipped = Some(state.flipped.clone());
    }
    let (q, kind, label) = (state.search.as_str(), state.kind_filter, state.label_filter);
    let mut open: Vec<String> = Vec::new();
    if settings.recent_assets.iter().any(|r| recent_matches(r, q, kind, label)) {
        open.push("recent".to_string());
    }
    for (dir, entries) in &state.dirs {
        let Some(entries) = entries else { continue };
        if !entries.iter().any(|(p, is_dir)| !*is_dir && path_matches(p, q, kind)) {
            continue;
        }
        // longest matching root, and only on a path-separator boundary - a plain starts_with let
        // root C:/media claim C:/mediaXYZ/clips and, with nested linked roots, keyed the wrong chain
        let root = project
            .linked_folders
            .iter()
            .chain(known_folders().iter().map(|(_, p)| p))
            .filter(|r| {
                dir == r.as_str()
                    || (dir.len() > r.len()
                        && dir.starts_with(r.as_str())
                        && matches!(dir.as_bytes()[r.len()], b'/' | b'\\'))
            })
            .max_by_key(|r| r.len());
        if let Some(root) = root {
            open.extend(dir_ancestors(root.as_str(), dir));
        }
    }
    for key in open {
        // once per search: if the user has since collapsed an auto-opened folder, leave it collapsed
        if state.search_opened.contains(&key) {
            continue;
        }
        if !state.flipped.iter().any(|k| *k == key) {
            state.flipped.push(key.clone());
        }
        state.search_opened.push(key);
    }
}

/// Shared borrows for the tree rows: they recurse, and would otherwise thread a dozen arguments each.
struct Tree<'a, 'b> {
    state: &'a mut LibraryState,
    project: &'a Project,
    settings: &'a Settings,
    used: &'a std::collections::HashSet<Id>,
    labels: &'a Labels,
    palette: &'a Palette,
    thumbs: &'a mut Option<&'b mut ThumbCache>,
    resp: &'a mut LibraryResponse,
    ops: &'a mut Vec<LibOp>,
    op_start: &'a mut bool,
    /// Every selectable row of this frame, in draw order - Shift+click ranges and the band read it.
    rows: &'a mut Vec<(Pick, egui::Rect)>,
    /// The click to resolve once every row is known.
    click: &'a mut Option<(Pick, bool, bool)>,
    /// settings.json edit asked for by a recent file's menu; `settings` is only borrowed shared here,
    /// so the browser applies it after the tree.
    rec: &'a mut Option<RecOp>,
    /// Folder -> its subfolders / the filtered assets directly in it, built once per frame (the tree
    /// used to rescan every folder and asset for each folder it drew).
    subs: std::collections::HashMap<String, Vec<String>>,
    files: std::collections::HashMap<String, Vec<usize>>,
    /// Every asset's path, lower-case - built the first time an open linked bin asks this frame (its files
    /// that are already assets draw as those assets, not twice).
    asset_paths: Option<HashSet<String>>,
    /// The file rows being drawn belong to a linked bin: they show an on-demand duration and their menu
    /// imports instead of opening.
    linked_rows: bool,
}

impl Tree<'_, '_> {
    /// Is this node open? Only the flip away from `dflt` is remembered, so a new folder inherits it.
    fn is_open(&self, key: &str, dflt: bool) -> bool {
        self.state.flipped.iter().any(|k| k == key) != dflt
    }

    /// Open / close a tree node from a click. With Shift it takes everything below along: opening marks
    /// the node so each bin under it opens as it is drawn (`cascade`); closing closes every one now.
    fn toggle(&mut self, key: &str, dflt: bool, shift: bool) {
        let open = !self.is_open(key, dflt);
        self.flip(key);
        if !shift {
            self.state.expand_under = None;
        } else if open {
            self.state.expand_under = Some(key.to_string());
        } else {
            self.collapse_under(key);
        }
    }

    /// Below a Shift+click-opened node: open this one too (disk folders only `EXPAND_DISK_DEPTH` deep).
    fn cascade(&mut self, key: &str, dflt: bool) {
        let Some(root) = self.state.expand_under.as_deref() else { return };
        let Some(rest) = key.strip_prefix(root).filter(|r| r.starts_with(['/', '\\'])) else { return };
        if key.starts_with("d:") && rest.matches(['/', '\\']).count() > EXPAND_DISK_DEPTH {
            return;
        }
        if !self.is_open(key, dflt) {
            self.flip(key);
        }
    }

    /// Shift+click closed `key`: close everything under it, so opening it again shows it tidy.
    fn collapse_under(&mut self, key: &str) {
        if self.state.expand_under.as_deref().is_some_and(|r| r.starts_with(key)) {
            self.state.expand_under = None;
        }
        let project = self.project;
        let linked = |k: &str| k.strip_prefix("f:").is_some_and(|n| project.linked_bin_of(n).is_some());
        let under = |k: &str| k.len() > key.len() && k.starts_with(key) && matches!(k.as_bytes()[key.len()], b'/' | b'\\');
        // closed by default (disk folders, linked bins): forget that they were opened
        self.state.flipped.retain(|k| !(under(k) && (k.starts_with("d:") || linked(k))));
        // open by default (the project's own bins): mark each one closed
        if let Some(name) = key.strip_prefix("f:") {
            for n in folder_tree_names(project) {
                let k = format!("f:{n}");
                if n.starts_with(&format!("{name}/")) && !linked(&k) && !self.state.flipped.contains(&k) {
                    self.state.flipped.push(k);
                }
            }
        }
    }

    fn flip(&mut self, key: &str) {
        match self.state.flipped.iter().position(|k| k == key) {
            Some(i) => {
                self.state.flipped.remove(i);
            }
            None => self.state.flipped.push(key.to_string()),
        }
    }

    /// The disclosure triangle at the head of a tree row, painted into `rect` (the row's own slot - the
    /// row is the only widget, so nothing splits its clicks). Painted, not written: ▸ and ▾ are tofu
    /// boxes in Segoe UI.
    fn paint_arrow(&self, ui: &egui::Ui, rect: egui::Rect, open: bool) {
        let c = rect.center();
        let pts = if open {
            vec![c + egui::vec2(-4.0, -2.0), c + egui::vec2(4.0, -2.0), c + egui::vec2(0.0, 3.5)]
        } else {
            vec![c + egui::vec2(-2.0, -4.0), c + egui::vec2(3.5, 0.0), c + egui::vec2(-2.0, 4.0)]
        };
        let col = if ui.rect_contains_pointer(rect) { self.palette.text } else { self.palette.text_dim };
        ui.painter().add(egui::Shape::convex_polygon(pts, col, egui::Stroke::NONE));
    }

    fn folder_icon(&self, ui: &mut egui::Ui, g: Glyph) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 14.0), egui::Sense::hover());
        match crate::ui::color_icons::Kind::for_glyph(g) {
            Some(k) => crate::ui::color_icons::paint(ui.painter(), rect, k),
            None => draw_glyph(ui.painter(), rect, g, self.palette.text_dim),
        }
    }

    /// Move what was dropped onto a folder row into that folder - the whole selection when the dragged
    /// asset was part of it, so a marquee of clips moves in one gesture.
    fn drop_asset(&mut self, r: &egui::Response, folder: &str) {
        let Some(p) = r.dnd_release_payload::<DragPayload>() else { return };
        let ids: Vec<Id> = match &*p {
            DragPayload::Asset(id) => vec![*id],
            DragPayload::Assets(ids) => ids.clone(),
            _ => return,
        };
        for id in ids {
            self.ops.push(LibOp::AssetFolder(id, folder.to_string()));
        }
        *self.op_start = true;
    }

    /// Register a drawn row and route its click (the selection is resolved once every row is known).
    /// A click only selects; a double-click opens a file in the Source monitor (`path` "" = a folder,
    /// whose caller opens it instead).
    fn hit(&mut self, ui: &egui::Ui, r: &egui::Response, pick: Pick, path: &str) {
        self.rows.push((pick.clone(), r.rect));
        if r.double_clicked() && !path.is_empty() {
            let id = if let Pick::Asset(id) = pick { Some(id) } else { None };
            self.resp.source = Some((PathBuf::from(path), id, true));
        }
        if r.clicked() {
            let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
            *self.click = Some((pick, ctrl, shift));
        } else if r.secondary_clicked() && !self.state.has(&pick) {
            // right-clicking outside the selection selects that one item first, like every explorer
            *self.click = Some((pick, false, false));
        }
    }

    /// Root 1 - "Project": the folders, sequences and files this project contains.
    fn imported(&mut self, ui: &mut egui::Ui, order: &[usize], flat: bool) {
        self.smart_bins(ui);
        if flat {
            self.sequences(ui, 0, true);
            self.assets(ui, 0, order);
            self.linked_hits(ui);
            return;
        }
        let names = folder_tree_names(self.project);
        for n in &names {
            self.subs.entry(parent_of(n).to_string()).or_default().push(n.clone());
        }
        for &i in order {
            self.files.entry(self.project.assets[i].folder.clone()).or_default().push(i);
        }
        self.folder(ui, "", 0, &names, order);
    }

    // ---- ws:media-library ----
    /// Saved filters above the folder tree: click one to apply it, "Save filter…" to keep the current
    /// one. Hidden entirely while there are no bins and no filter to save - an empty library stays clean.
    fn smart_bins(&mut self, ui: &mut egui::Ui) {
        let bins = self.project.smart_bins.clone();
        let saving = self.state.new_bin.is_some();
        if bins.is_empty() && !filter_active(self.state) && !saving {
            return;
        }
        ui.horizontal(|ui| {
            ui.add_space(indent(0));
            self.folder_icon(ui, Glyph::Star);
            ui.label(RichText::new("Smart Bins").small().strong().color(self.palette.text_dim));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !saving
                    && filter_active(self.state)
                    && ui
                        .small_button("Save filter…")
                        .on_hover_text("Keep the current search and filters as a Smart Bin")
                        .clicked()
                {
                    self.state.new_bin = Some(String::new());
                }
            });
        });
        for (i, b) in bins.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.add_space(indent(1) + ARROW);
                self.folder_icon(ui, Glyph::Search);
                let r = ui.selectable_label(false, &b.name).on_hover_text(&b.query);
                if r.clicked() {
                    apply_bin(self.state, &b.query);
                }
                menu::context(&r, |ui| {
                    if menu::row(ui, Some(Glyph::Cross), "Delete", "").clicked() {
                        self.ops.push(LibOp::SmartBinDelete(i));
                        *self.op_start = true;
                    }
                });
            });
        }
        if saving {
            let mut done = None;
            ui.horizontal(|ui| {
                ui.add_space(indent(1) + ARROW);
                self.folder_icon(ui, Glyph::Search);
                done = inline_edit(ui, self.state.new_bin.as_mut().unwrap());
            });
            if let Some(name) = done {
                if !name.is_empty() {
                    let bin = SmartBin { name, query: bin_query(self.state) };
                    self.ops.push(LibOp::SmartBinSave(bin));
                    *self.op_start = true;
                }
                self.state.new_bin = None;
            }
        }
        ui.separator(); // the section ends where the bins begin
    }

    /// The subfolders of `path` (folders first, like an explorer), then the assets that live in it.
    /// In the gallery the subfolders are cards; an open one's contents follow the grid under its name.
    fn folder(&mut self, ui: &mut egui::Ui, path: &str, depth: usize, names: &[String], order: &[usize]) {
        let mut subs: Vec<String> = self.subs.get(path).cloned().unwrap_or_default();
        // a linked bin (or a sub-bin of one): its folder's sub-folders join the bins, its files follow the
        // assets. Read one level, on a worker, now that it is open.
        let (mut disk, mut note) = (Vec::new(), None);
        if let Some(dir) = (!path.is_empty()).then(|| self.project.linked_bin_dir(path)).flatten() {
            match self.state.linked.listing(&dir) {
                LinkedState::Ready(l) => {
                    for d in &l.dirs {
                        let child = format!("{path}/{d}");
                        if !subs.contains(&child) {
                            subs.push(child);
                        }
                    }
                    subs.sort_by(|a, b| crate::engine::folder_import::natural_cmp(a, b));
                    let known = self.asset_paths();
                    disk = l.files.iter().filter(|f| !known.contains(&crate::paths::key(f))).cloned().collect();
                    if l.files.is_empty() && l.dirs.is_empty() {
                        note = Some("(empty)");
                    }
                }
                LinkedState::Pending => note = Some("Listing…"),
                LinkedState::Missing => note = Some("(folder not found)"),
            }
        }
        if self.state.view == 1 {
            let w = TILE * self.state.zoom;
            let mut open = Vec::new();
            tile_grid(ui, indent(depth) + ARROW, &subs, w, |ui, child| {
                if self.folder_head(ui, child, depth, names, order) {
                    open.push(child.clone());
                }
            });
            for child in open {
                self.caption(ui, depth, child.rsplit('/').next().unwrap_or(&child));
                self.folder(ui, &child, depth + 1, names, order);
            }
        } else {
            for child in &subs {
                if self.folder_head(ui, child, depth, names, order) {
                    self.folder(ui, child, depth + 1, names, order);
                }
            }
        }
        // the "New folder" field appears under the folder it was asked for
        if self.state.new_folder.as_ref().is_some_and(|(p, _)| p == path) {
            let mut done = None;
            ui.horizontal(|ui| {
                ui.add_space(indent(depth) + ARROW);
                self.folder_icon(ui, Glyph::Folder);
                let (_, buf) = self.state.new_folder.as_mut().unwrap();
                done = inline_edit(ui, buf);
            });
            if let Some(name) = done {
                if !name.is_empty() {
                    let full = if path.is_empty() { name } else { format!("{path}/{name}") };
                    self.ops.push(LibOp::FolderNew(full));
                    *self.op_start = true;
                }
                self.state.new_folder = None;
            }
        }
        if path.is_empty() {
            self.sequences(ui, depth, false); // sequences live at the root, after the folders
        }
        let here: Vec<usize> = self.files.get(path).cloned().unwrap_or_default();
        self.assets(ui, depth, &here);
        if let Some(n) = note.filter(|_| here.is_empty()) {
            ui.horizontal(|ui| {
                ui.add_space(indent(depth) + ARROW);
                ui.weak(n);
            });
        }
        if !disk.is_empty() {
            self.linked_rows = true;
            self.files(ui, depth, &disk, false);
            self.linked_rows = false;
        }
    }

    /// Lower-case paths of every asset, once per frame.
    fn asset_paths(&mut self) -> &HashSet<String> {
        let p = self.project;
        self.asset_paths.get_or_insert_with(|| p.assets.iter().map(|a| crate::paths::key(&a.path)).collect())
    }

    /// A search over the Library also finds files in the linked folders that have been listed (opened)
    /// so far; folders nobody opened are not read for it.
    fn linked_hits(&mut self, ui: &mut egui::Ui) {
        let st = &*self.state;
        if st.search.is_empty() || st.label_filter != 0 || st.unused_only || !matches!(st.kind_filter, 0..=3) {
            return;
        }
        let roots: Vec<String> = self.project.linked_bins.iter().map(|b| b.path.clone()).collect();
        let (q, kind) = (st.search.clone(), st.kind_filter);
        let mut hits: Vec<String> = Vec::new();
        for (dir, l) in self.state.linked.listed() {
            let d = dir.to_string_lossy();
            if !roots.iter().any(|r| d.len() >= r.len() && d.is_char_boundary(r.len()) && d[..r.len()].eq_ignore_ascii_case(r)) {
                continue;
            }
            hits.extend(l.files.iter().filter(|f| path_matches(f, &q, kind)).cloned());
        }
        let known = self.asset_paths();
        hits.retain(|f| !known.contains(&crate::paths::key(f)));
        hits.sort_by(|a, b| crate::engine::folder_import::natural_cmp(split_path(a).0, split_path(b).0));
        hits.dedup();
        self.linked_rows = true;
        self.files(ui, 0, &hits, false);
        self.linked_rows = false;
    }

    /// One project folder's row/card (or its rename field), with its menu and drop target; true = open.
    fn folder_head(
        &mut self,
        ui: &mut egui::Ui,
        child: &String,
        depth: usize,
        names: &[String],
        order: &[usize],
    ) -> bool {
        let key = format!("f:{child}");
        let last = child.rsplit('/').next().unwrap_or(child).to_string();
        let renaming = self.state.rename_folder.as_ref().is_some_and(|(o, _)| o == child);
        if let Some(lb) = self.project.linked_bin_of(child).cloned().filter(|_| !renaming) {
            return self.linked_head(ui, child, &key, &last, depth, &lb);
        }
        let kids = self.subs.contains_key(child.as_str()) || self.files.contains_key(child.as_str());
        if self.state.rename_folder.as_ref().is_some_and(|(o, _)| o == child) {
            let mut renamed = None;
            ui.horizontal(|ui| {
                ui.add_space(indent(depth) + ARROW);
                self.folder_icon(ui, Glyph::Folder);
                let (_, buf) = self.state.rename_folder.as_mut().unwrap();
                renamed = inline_edit(ui, buf);
            });
            if let Some(new_last) = renamed {
                if !new_last.is_empty() && new_last != last {
                    let parent = parent_of(child);
                    let new = if parent.is_empty() { new_last } else { format!("{parent}/{new_last}") };
                    self.ops.push(LibOp::FolderRename(child.clone(), new));
                    *self.op_start = true;
                }
                self.state.rename_folder = None;
            }
            return kids && self.is_open(&key, true);
        }
        let r = self.folder_item(ui, Pick::Folder(child.clone()), &key, &last, depth, true, kids, None);
        if r.clicked() {
            self.state.folder = Some(child.clone()); // the subtree a search is limited to
        }
        menu::context(&r, |ui| {
            if menu::row(ui, Some(Glyph::Folder), "New folder", "").clicked() {
                self.state.new_folder = Some((child.clone(), String::new()));
            }
            if menu::row(ui, None, "Rename", "").clicked() {
                self.state.rename_folder = Some((child.clone(), last.clone()));
            }
            if menu::row(ui, Some(Glyph::Cross), "Delete", "").clicked() {
                self.ops.push(LibOp::FolderDelete(child.clone()));
                *self.op_start = true;
            }
        });
        self.drop_asset(&r, child);
        kids && self.is_open(&key, true)
    }

    /// A linked bin's row (or a sub-bin of one: a folder below it on disk). Starts closed - opening it is
    /// what reads the folder. A link glyph marks the bin; a missing folder shows a warning and offers Relink.
    fn linked_head(
        &mut self,
        ui: &mut egui::Ui,
        child: &String,
        key: &str,
        last: &str,
        depth: usize,
        lb: &crate::model::LinkedBin,
    ) -> bool {
        let top = lb.bin == *child;
        let offline = self.state.linked.online(&lb.path) == Some(false);
        let warn = ui.visuals().warn_fg_color;
        let badge = if offline {
            Some((Glyph::Warning, warn, "Offline"))
        } else if top {
            Some((Glyph::Link, self.palette.text_dim, "Linked"))
        } else {
            None
        };
        #[cfg(test)]
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("lib_linked_offline", child.as_str())), offline));
        let r = self.folder_item(ui, Pick::Folder(child.clone()), key, last, depth, false, !offline, badge);
        if r.clicked() {
            self.state.folder = Some(child.clone());
        }
        let dir = self.project.linked_bin_dir(child).unwrap_or_default();
        menu::context(&r, |ui| {
            if top
                && menu::row(ui, Some(Glyph::Folder), "Relink…", "")
                    .on_hover_text("Point the bin at the folder's new place")
                    .clicked()
            {
                if let Some(p) = rfd::FileDialog::new().set_title("Relink bin").pick_folder() {
                    self.ops.push(LibOp::RelinkBin(child.clone(), p.to_string_lossy().into_owned()));
                    *self.op_start = true;
                }
            }
            if !offline && menu::row(ui, None, "Refresh", "").clicked() {
                self.state.linked.forget(&dir);
            }
            if menu::row(ui, Some(Glyph::Folder), crate::paths::per_os!("Reveal in Explorer", "Reveal in Finder"), "").clicked() {
                #[cfg(windows)]
                let _ = std::process::Command::new("explorer").arg(&dir).spawn();
                #[cfg(target_os = "macos")]
                crate::mac::workspace::open(&dir.to_string_lossy());
            }
            if !top {
                return;
            }
            if menu::row(ui, None, "Rename", "").clicked() {
                self.state.rename_folder = Some((child.clone(), last.to_string()));
            }
            ui.separator();
            if !offline
                && menu::row(ui, Some(Glyph::ImportArrow), "Convert to regular bin", "")
                    .on_hover_text("Import every file in it now; the bin stops following the folder")
                    .clicked()
            {
                self.resp.convert_bin = Some(child.clone());
            }
            if menu::row(ui, Some(Glyph::Cross), "Unlink", "").on_hover_text("Files already used stay in the project").clicked() {
                self.ops.push(LibOp::UnlinkBin(child.clone()));
                *self.op_start = true;
            }
        });
        self.drop_asset(&r, child);
        let tip = if offline { format!("{} - not found", dir.display()) } else { dir.display().to_string() };
        r.on_hover_text(tip);
        !offline && self.is_open(key, false)
    }

    /// A folder as a full-width row (with its disclosure arrow) or a gallery card, the same size and hit
    /// area as a file, in the same selection: click selects, double-click opens / closes it.
    #[allow(clippy::too_many_arguments)]
    fn folder_item(
        &mut self,
        ui: &mut egui::Ui,
        pick: Pick,
        key: &str,
        name: &str,
        depth: usize,
        dflt: bool,
        kids: bool,
        badge: Option<(Glyph, egui::Color32, &str)>,
    ) -> egui::Response {
        self.cascade(key, dflt);
        let sel = self.state.has(&pick);
        let (id, palette, zoom) = (egui::Id::new(("folder", key)), self.palette, self.state.zoom);
        let mut arrow = None;
        let r = if self.state.view == 1 {
            let art = Art::Icon(Glyph::Folder);
            let tag = badge.map_or("Folder", |b| b.2);
            tile(ui, id, (), sel, tag, name, palette.text, palette, art, TILE * zoom, None).0
        } else {
            // ONE widget for the whole row - indent, arrow, icon and name - so a double-click anywhere on
            // it opens / closes the folder; a click on the arrow's slot toggles instead of selecting
            let h = ROW_H * zoom;
            let mut slot = egui::Rect::NOTHING;
            let r = row(ui, id, (), sel, None, |ui| {
                ui.add_space(indent(depth));
                slot = ui.allocate_exact_size(egui::vec2(ARROW, h), egui::Sense::hover()).0;
                let (rect, _) = ui.allocate_exact_size(egui::vec2(h * 16.0 / 9.0, h), egui::Sense::hover());
                paint_art(ui, rect, Art::Icon(Glyph::Folder), palette);
                ui.label(if sel { RichText::new(name).strong() } else { RichText::new(name) });
                if let Some((g, c, _)) = badge {
                    let (b, _) = ui.allocate_exact_size(egui::vec2(14.0, 12.0), egui::Sense::hover());
                    draw_glyph(ui.painter(), b, g, c);
                }
            })
            .0;
            arrow = kids.then_some(slot);
            r
        };
        let on_arrow = arrow.is_some_and(|a| r.clicked() && r.interact_pointer_pos().is_some_and(|p| a.contains(p)));
        let shift = ui.input(|i| i.modifiers.shift);
        if on_arrow {
            self.rows.push((pick, r.rect));
            self.toggle(key, dflt, shift);
        } else {
            self.hit(ui, &r, pick, "");
        }
        if r.double_clicked() {
            self.toggle(key, dflt, shift);
        }
        if let Some(a) = arrow {
            self.paint_arrow(ui, a, self.is_open(key, dflt));
        }
        r
    }

    /// The name over an open folder's contents in the gallery (its card is up in the grid).
    fn caption(&self, ui: &mut egui::Ui, depth: usize, name: &str) {
        ui.horizontal(|ui| {
            ui.add_space(indent(depth));
            self.folder_icon(ui, Glyph::Folder);
            ui.weak(name);
        });
    }

    // ---- ws:library-surface ----
    /// The project's sequences, as rows or tiles: drag one onto the timeline to nest it (with its linked
    /// audio), double-click to open it, right-click for Open / Add to timeline / Rename / Delete.
    /// `flat` = a search or filter is on: only the "Seq" kind shows them, name-matched.
    fn sequences(&mut self, ui: &mut egui::Ui, depth: usize, flat: bool) {
        let st = &*self.state;
        // ponytail: a sequence has no label and no "used" flag, so those two filters just hide them
        if flat && (!matches!(st.kind_filter, 0 | 4) || st.label_filter != 0 || st.unused_only) {
            return;
        }
        let q = st.search.to_lowercase();
        let seqs: Vec<(Id, String)> = self
            .project
            .sequences
            .iter()
            .filter(|s| s.name.to_lowercase().contains(&q))
            .map(|s| (s.id, s.name.clone()))
            .collect();
        if self.state.view == 1 {
            let w = TILE * self.state.zoom;
            tile_grid(ui, indent(depth) + ARROW, &seqs, w, |ui, (id, name)| {
                let payload = DragPayload::Sequence(*id);
                let tag = kind_tag(ClipKind::Sequence);
                let (text, palette) = (self.palette.text, self.palette);
                let art = Art::Icon(Glyph::Sequence);
                let sel = self.state.has(&Pick::Seq(*id));
                let (r, _) =
                    tile(ui, egui::Id::new(("seq_tile", *id)), payload, sel, tag, name, text, palette, art, w, None);
                self.hit(ui, &r, Pick::Seq(*id), "");
                self.sequence_menu(&r, *id, name);
            });
        } else {
            for (id, name) in &seqs {
                self.sequence_row(ui, depth, *id, name);
            }
        }
    }

    fn sequence_row(&mut self, ui: &mut egui::Ui, depth: usize, id: Id, name: &str) {
        if self.state.rename_seq.as_ref().is_some_and(|(s, _)| *s == id) {
            let mut done = None;
            ui.horizontal(|ui| {
                ui.add_space(indent(depth) + ARROW);
                self.folder_icon(ui, Glyph::Sequence);
                let (_, buf) = self.state.rename_seq.as_mut().unwrap();
                done = inline_edit(ui, buf);
            });
            if let Some(new) = done {
                if !new.is_empty() && new != name {
                    self.ops.push(LibOp::SeqRename(id, new));
                    *self.op_start = true;
                }
                self.state.rename_seq = None;
            }
            return;
        }
        let (palette, h, columns) = (self.palette, ROW_H * self.state.zoom, &self.settings.library_columns);
        let dur = duration_text(self.project.sequence_duration(id));
        let editing = self.project.editing == Some(id);
        let sel = self.state.has(&Pick::Seq(id));
        let (r, _) = row(ui, egui::Id::new(("seq", id)), DragPayload::Sequence(id), sel, None, |ui| {
            ui.add_space(indent(depth) + ARROW);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(h * 16.0 / 9.0, h), egui::Sense::hover());
            paint_art(ui, rect, Art::Icon(Glyph::Sequence), palette);
            let text = RichText::new(name);
            ui.label(if editing { text.strong() } else { text });
            for c in columns {
                match c.as_str() {
                    "kind" => ui.weak(kind_tag(ClipKind::Sequence)),
                    "duration" => ui.weak(&dur),
                    _ => continue,
                };
            }
        });
        self.hit(ui, &r, Pick::Seq(id), "");
        self.sequence_menu(&r, id, name);
    }

    /// A click selects a sequence, a double-click opens it; its right-click menu.
    // ponytail: the Source monitor plays files only, so a selected sequence previews nothing there
    fn sequence_menu(&mut self, r: &egui::Response, id: Id, name: &str) {
        if r.double_clicked() {
            self.resp.open_sequence = Some(id);
        }
        menu::context(&r, |ui| {
            if menu::row(ui, Some(Glyph::Sequence), "Open", "").clicked() {
                self.resp.open_sequence = Some(id);
            }
            if menu::row(ui, Some(Glyph::Append), "Add to timeline at playhead", "").clicked() {
                self.resp.add_sequence = Some(id);
            }
            ui.separator();
            if menu::row(ui, None, "Rename", "").clicked() {
                self.state.rename_seq = Some((id, name.to_string()));
            }
            if menu::row(ui, Some(Glyph::Cross), "Delete", "")
                .on_hover_text("Also removes its clips - Undo brings both back")
                .clicked()
            {
                // every selected sequence when this one is among them
                let all = match self.state.sel_seqs.contains(&id) {
                    true => self.state.sel_seqs.clone(),
                    false => vec![id],
                };
                self.ops.extend(all.into_iter().map(LibOp::SeqDelete));
                *self.op_start = true;
            }
        });
        r.clone().on_hover_text("Drag onto the timeline to nest it · double-click to open");
    }

    /// A run of assets, as rows or as gallery tiles (already filtered and sorted by the caller). In
    /// the list, a subclip sits indented under its parent when both are in the run - recursively, so
    /// a subclip-of-a-subclip nests under ITS parent instead of never being drawn at all.
    fn assets(&mut self, ui: &mut egui::Ui, depth: usize, list: &[usize]) {
        if self.state.view == 1 {
            let w = TILE * self.state.zoom;
            tile_grid(ui, indent(depth) + ARROW, list, w, |ui, &i| self.asset_tile(ui, i));
        } else {
            let ids: HashSet<Id> = list.iter().map(|&i| self.project.assets[i].id).collect();
            let mut kids: std::collections::HashMap<Id, Vec<usize>> = Default::default();
            for &i in list {
                if let Some(p) = self.project.assets[i].parent {
                    kids.entry(p).or_default().push(i);
                }
            }
            for &i in list {
                let a = &self.project.assets[i];
                if a.parent.is_some_and(|p| ids.contains(&p)) {
                    continue; // drawn under its parent below, at whatever depth that turns out to be
                }
                self.asset_and_kids(ui, depth, &kids, i);
            }
        }
    }

    /// Draw asset row `i`, then every row in `list` that is its child, one level deeper - and so on
    /// for THEIR children, so nesting isn't capped at one level (a grandchild used to be skipped by
    /// `assets` above as "drawn under its parent" and then never actually drawn by anyone).
    fn asset_and_kids(&mut self, ui: &mut egui::Ui, depth: usize, kids: &std::collections::HashMap<Id, Vec<usize>>, i: usize) {
        let id = self.project.assets[i].id;
        self.asset_row(ui, depth, i);
        for &j in kids.get(&id).map(Vec::as_slice).unwrap_or(&[]) {
            self.asset_and_kids(ui, depth + 1, kids, j);
        }
    }

    fn asset_row(&mut self, ui: &mut egui::Ui, depth: usize, i: usize) {
        let a = &self.project.assets[i];
        // ---- ws:library-surface ----
        // a subclip being renamed: an inline field in place of its row (its name is its description)
        if self.state.rename_asset.as_ref().is_some_and(|(x, _)| *x == a.id) {
            let (id, sub, old) = (a.id, a.parent.is_some(), display_name(self.project, a));
            let mut done = None;
            ui.horizontal(|ui| {
                ui.add_space(indent(depth) + ARROW);
                self.folder_icon(ui, Glyph::Chain);
                let (_, buf) = self.state.rename_asset.as_mut().unwrap();
                if buf.is_empty() {
                    *buf = old.clone(); // F2 / click-and-wait open it empty
                }
                done = inline_edit(ui, buf);
            });
            if let Some(new) = done {
                if !new.is_empty() && new != old {
                    self.ops.push(if sub { LibOp::AssetDesc(id, new) } else { LibOp::AssetName(id, new) });
                    *self.op_start = true;
                }
                self.state.rename_asset = None;
            }
            return;
        }
        // click an already-selected asset's name, then hold still for a second: rename in place
        let now = ui.input(|i| i.time);
        if let Some((aid, t)) = self.state.rename_arm {
            if aid == a.id && now - t >= 1.0 {
                self.state.rename_arm = None;
                if self.state.sel_ids.len() <= 1 && self.state.selected == Some(a.id) {
                    self.state.rename_asset = Some((a.id, String::new()));
                    ui.ctx().request_repaint();
                    return;
                }
            }
        }
        let selected = self.state.sel_ids.contains(&a.id);
        let tint = (a.label != 0).then(|| lbl_color(self.labels, a.label, self.palette));
        let used = self.used.contains(&a.id);
        let offline = self.state.offline.contains(&a.id);
        // the proxy lookup stats the file for some containers: only rows on screen pay for it
        let pstatus = if row_visible(ui, ROW_H * self.state.zoom) {
            crate::media::proxy::status(a, self.settings.use_proxies, self.settings.proxy_height)
        } else {
            ProxyStatus::NotNeeded
        };
        let (palette, thumbs, h) = (self.palette, &mut *self.thumbs, ROW_H * self.state.zoom);
        let (columns, labels) = (&self.settings.library_columns, self.labels);
        let payload = drag_payload(self.state, Pick::Asset(a.id));
        let shown = display_name(self.project, a);
        let mut name_rect = egui::Rect::NOTHING;
        let (r, add) = row(ui, egui::Id::new(("asset", a.id)), payload, selected, None, |ui| {
            ui.add_space(indent(depth) + ARROW);
            // label tint: a colour bar on the left and the name in the same colour
            if let Some(c) = tint {
                let (bar, _) = ui.allocate_exact_size(egui::vec2(3.0, h), egui::Sense::hover());
                ui.painter().rect_filled(bar, 1.0, c);
            }
            let visible = row_visible(ui, h);
            row_art(ui, thumbs, &a.path, palette, h);
            if a.parent.is_some() {
                let (g, gr) = ui.allocate_exact_size(egui::vec2(14.0, 12.0), egui::Sense::hover());
                draw_glyph(ui.painter(), g, Glyph::Chain, palette.text_dim);
                gr.on_hover_text(format!("Subclip of {}", a.name()));
            }
            let mut name = RichText::new(shown);
            if let Some(c) = tint {
                name = name.color(c);
            }
            name_rect = ui.label(if selected { name.strong() } else { name }).rect;
            // the configured columns, in order; tags last (they truncate against the row's edge)
            for c in columns.iter().filter(|c| c.as_str() != "tags") {
                match c.as_str() {
                    "kind" => ui.weak(asset_tag(a)),
                    "duration" => ui.weak(dur_cell(a)),
                    "fps" if a.kind == ClipKind::Video && a.fps > 0.0 => ui.weak(format!("{:.2} fps", a.fps)),
                    // ponytail: one stat per VISIBLE row per frame; memoise on the asset if a
                    // network drive ever makes it hitch
                    "size" if visible => match std::fs::metadata(&a.path) {
                        Ok(m) => ui.weak(size_text(m.len())),
                        Err(_) => ui.weak(" - "),
                    },
                    "label" if a.label != 0 => ui.weak(lbl_name(labels, a.label)),
                    "proxy" => match pstatus {
                        ProxyStatus::Ready => ui.weak("proxy"),
                        ProxyStatus::Queued => ui.weak("proxy queued"),
                        ProxyStatus::Building(f) => ui.weak(format!("proxy {:.0} %", f * 100.0)),
                        ProxyStatus::Failed => ui.weak("proxy failed"),
                        ProxyStatus::NotNeeded => continue,
                    },
                    _ => continue,
                };
            }
            if offline {
                let (g, gr) = ui.allocate_exact_size(egui::vec2(14.0, 12.0), egui::Sense::hover());
                draw_glyph(ui.painter(), g, Glyph::Warning, ui.visuals().warn_fg_color);
                gr.on_hover_text("File not found - right-click ▸ Relink…");
                #[cfg(test)]
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("lib_offline_badge", a.id)), true));
            }
            if used {
                let (d, _) = ui.allocate_exact_size(egui::vec2(8.0, 12.0), egui::Sense::hover());
                ui.painter().circle_filled(d.center(), 3.0, palette.accent);
                ui.allocate_response(egui::Vec2::ZERO, egui::Sense::hover()).on_hover_text("Used in the timeline");
            }
            // proxy pipeline badge - Queued/Building only (Ready is the steady state, no chrome);
            // before the tags, which are truncated against content_right and could clip it
            match pstatus {
                ProxyStatus::Queued | ProxyStatus::Building(_) => {
                    let (g, gr) = ui.allocate_exact_size(egui::vec2(14.0, 12.0), egui::Sense::hover());
                    crate::ui::tools::draw_glyph(ui.painter(), g, crate::ui::tools::Glyph::Proxy, palette.text_dim);
                    gr.on_hover_text(match pstatus {
                        ProxyStatus::Building(f) => format!("Building proxy - {:.0} %", f * 100.0),
                        _ => "Proxy queued (builds run one at a time)".to_string(),
                    });
                }
                // the Proxy column says it in words while it is shown
                ProxyStatus::Failed if !columns.iter().any(|c| c == "proxy") => {
                    ui.weak("proxy failed").on_hover_text("The original plays instead");
                }
                _ => {}
            }
            if columns.iter().any(|c| c == "tags") && !a.tags.is_empty() {
                ui.add(egui::Label::new(RichText::new(a.tags.join(" · ")).weak().small()).truncate());
            }
        });
        let (id, path) = (a.id, a.path.clone());
        if r.double_clicked() || r.dragged() {
            self.state.rename_arm = None;
        } else if r.clicked() {
            let plain = ui.input(|i| !i.modifiers.any());
            let on_name = r.interact_pointer_pos().is_some_and(|p| name_rect.contains(p));
            let was_only = selected && self.state.sel_ids.len() <= 1;
            self.state.rename_arm = (plain && on_name && was_only).then_some((id, now));
            if self.state.rename_arm.is_some() {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(1050));
            }
        }
        self.hit(ui, &r, Pick::Asset(id), &path);
        if add {
            self.resp.add_to_timeline.push(id);
        }
        self.asset_menu(&r, i);
    }

    fn asset_tile(&mut self, ui: &mut egui::Ui, i: usize) {
        let a = &self.project.assets[i];
        if self.state.rename_asset.as_ref().is_some_and(|(x, _)| *x == a.id) {
            let (id, sub, old) = (a.id, a.parent.is_some(), display_name(self.project, a));
            let (_, buf) = self.state.rename_asset.as_mut().unwrap();
            if buf.is_empty() {
                *buf = old.clone();
            }
            if let Some(new) = inline_edit(ui, buf) {
                if !new.is_empty() && new != old {
                    self.ops.push(if sub { LibOp::AssetDesc(id, new) } else { LibOp::AssetName(id, new) });
                    *self.op_start = true;
                }
                self.state.rename_asset = None;
            }
            return;
        }
        let selected = self.state.sel_ids.contains(&a.id);
        let tint = (a.label != 0).then(|| lbl_color(self.labels, a.label, self.palette)).unwrap_or(self.palette.text);
        let w = TILE * self.state.zoom;
        let art = if tile_visible(ui, w, self.state.zoom) {
            file_art(ui, self.thumbs, &a.path, (w * 0.56 * 2.0) as u32)
        } else {
            Art::Icon(fallback_glyph(ext_class(&a.path)))
        };
        let id = egui::Id::new(("tile", a.id));
        let payload = drag_payload(self.state, Pick::Asset(a.id));
        let button = None;
        let mut tag = match crate::media::proxy::status(a, self.settings.use_proxies, self.settings.proxy_height) {
            crate::media::proxy::ProxyStatus::Building(f) => {
                format!("{} · proxy {:.0} %", asset_tag(a), f * 100.0)
            }
            crate::media::proxy::ProxyStatus::Queued => format!("{} · proxy queued", asset_tag(a)),
            crate::media::proxy::ProxyStatus::Failed => format!("{} · proxy failed", asset_tag(a)),
            _ => asset_tag(a).to_string(),
        };
        if a.parent.is_some() {
            tag.push_str(" · sub");
        }
        if self.state.offline.contains(&a.id) {
            tag.push_str(" · OFFLINE");
        }
        let (r, add) = tile(ui, id, payload, selected, &tag, &display_name(self.project, a), tint, self.palette, art, w, button);
        let (aid, path) = (a.id, a.path.clone());
        self.hit(ui, &r, Pick::Asset(aid), &path);
        if add {
            self.resp.add_to_timeline.push(aid);
        }
        self.asset_menu(&r, i);
        r.on_hover_text(&path);
    }

    /// Every id the menu acts on: the whole selection when the item is part of it, else just it.
    fn menu_targets(&self, id: Id) -> Vec<Id> {
        if self.state.sel_ids.contains(&id) {
            self.state.sel_ids.clone()
        } else {
            vec![id]
        }
    }

    /// An asset's right-click menu; it acts on the whole selection when the asset is part of it.
    /// ponytail: Convert… with options and Compress… each take one file, so a multi-selection's
    /// Convert… goes straight to the quick per-id path and Compress… opens on the clicked asset.
    fn asset_menu(&mut self, r: &egui::Response, i: usize) {
        let a = &self.project.assets[i];
        let (labels, palette) = (self.labels, self.palette);
        let ids = self.menu_targets(a.id);
        let offline = ids.iter().any(|id| self.state.offline.contains(id));
        let first = self.project.asset(ids[0]).unwrap_or(a);
        let project = self.project;
        menu::context(&r, |ui| {
            if ids.len() > 1 {
                ui.weak(format!("{} selected", ids.len()));
            }
            // ---- ws:library-surface ----
            if menu::row(ui, Some(Glyph::PlayRect), "Open in Source", "").clicked() {
                self.resp.source = Some((PathBuf::from(&first.path), Some(first.id), false));
            }
            if place_verbs(ui, self.resp) {
                self.resp.add_to_timeline.extend(ids.iter().copied());
            }
            // ---- ws:audio-visualizer ----
            let songs: Vec<Id> =
                ids.iter().copied().filter(|id| project.asset(*id).is_some_and(|a| a.kind == ClipKind::Audio)).collect();
            if !songs.is_empty() && menu::row(ui, Some(Glyph::Waveform), "Add with Audio Visualizer", "").clicked() {
                self.resp.add_with_visualizer = songs;
            }
            ui.separator();
            // a subclip's name is its own (its description); a file's name is its file name
            if menu::row(ui, None, "Rename", "F2").clicked() {
                self.state.rename_asset = Some((a.id, String::new()));
            }
            if menu::row(ui, Some(Glyph::Notepad), "Info…", "")
                .on_hover_text("Description, tags, label, folder")
                .clicked()
            {
                self.state.info = Some(Pick::Asset(a.id));
            }
            // ---- ws:player-metadata ----
            menu::sub(ui, None, "Apply metadata preset", |ui| {
                for (n, p) in self.settings.metadata_presets.iter().enumerate() {
                    if menu::row(ui, None, &p.name, "").clicked() {
                        self.resp.metadata_preset = Some((ids.clone(), n));
                    }
                }
                if !self.settings.metadata_presets.is_empty() {
                    ui.separator();
                }
                if menu::row(ui, None, "Metadata presets…", "").clicked() {
                    self.resp.metadata_settings = true;
                }
            });
            match label_menu(ui, a.label, labels, palette) {
                Some(LabelPick::Set(l)) => {
                    for id in &ids {
                        self.ops.push(LibOp::AssetLabel(*id, l));
                    }
                    *self.op_start = true;
                }
                Some(LabelPick::Edit) => self.resp.edit_labels = true,
                None => {}
            }
            menu::sub(ui, Some(Glyph::Folder), "Move to folder", |ui| {
                // only while this submenu is open: every asset row is drawn each frame, and the list is
                // O(assets) - per row it was O(assets^2) per frame, most of the UI frame at 200 assets
                let folders = folder_tree_names(project);
                for f in std::iter::once("").chain(folders.iter().map(String::as_str)) {
                    if menu::row(ui, None, if f.is_empty() { "(top level)" } else { f }, "").clicked() {
                        for id in &ids {
                            self.ops.push(LibOp::AssetFolder(*id, f.to_string()));
                        }
                        *self.op_start = true;
                    }
                }
            });
            ui.separator();
            // ---- ws:media-library ----
            // both act on the library selection, which this right-click has just made include `a`
            menu::action_item(ui, Action::NewSubclip);
            if offline {
                menu::action_item(ui, Action::RelinkMedia);
            }
            // ---- ws:forum-ui: swap the footage, keep every cut that uses it ----
            if ids.len() == 1
                && first.kind != ClipKind::Sequence
                && menu::row(ui, None, "Replace Media…", "")
                    .on_hover_text("Point this item at another file; the clips that use it keep their cuts")
                    .clicked()
            {
                self.resp.replace_media = Some(first.id);
            }
            if menu::row(ui, Some(Glyph::Folder), crate::paths::per_os!("Reveal in Explorer", "Reveal in Finder"), "").clicked() {
                crate::contextmenu::reveal(std::path::Path::new(&first.path));
            }
            // ---- ws:parity-io ----
            if menu::row(ui, None, "Properties…", "").on_hover_text("Streams, codecs, colour and bitrate").clicked() {
                self.resp.properties = Some(first.id);
            }
            let videos: Vec<String> = ids
                .iter()
                .filter_map(|id| self.project.asset(*id))
                .filter(|a| a.kind == ClipKind::Video)
                .map(|a| a.path.clone())
                .collect();
            if !videos.is_empty() {
                menu::sub(ui, Some(Glyph::Proxy), "Proxies", |ui| {
                    if menu::row(ui, None, "Regenerate proxy", "").clicked() {
                        self.resp.regen_proxy.extend(videos.iter().cloned());
                    }
                    for (label, mode) in [("Proxy: automatic", None), ("Proxy: always", Some(true)), ("Proxy: never", Some(false))] {
                        if menu::row(ui, None, label, "").clicked() {
                            self.resp.proxy_mode.extend(ids.iter().map(|id| (*id, mode)));
                        }
                    }
                });
            }
            menu::sub(ui, None, "Convert To", |ui| {
                for t in crate::engine::convert::TARGETS {
                    if menu::row(ui, None, t, "").clicked() {
                        self.resp.convert.extend(ids.iter().map(|id| (*id, (*t).to_string())));
                    }
                }
            });
            // ---- ws:parity-editing ----
            let r = menu::row(ui, None, "Make Montage", "").on_hover_text(
                "The selected photos and clips end to end at the end of the timeline, with a pan-and-zoom on photos \
                 and dissolves between them. A selected song plays underneath and the photos stretch to fit it.",
            );
            if r.clicked() {
                self.resp.montage = Some(ids.clone());
            }
            menu::sub(ui, None, "Export Each As", |ui| {
                for t in crate::engine::convert::TARGETS {
                    let r = menu::row(ui, None, t, "")
                        .on_hover_text("Write each selected file to a folder you pick, one after another, with the export settings");
                    if r.clicked() {
                        self.resp.batch_export = Some((ids.clone(), (*t).to_string()));
                    }
                }
            });
            if menu::row(ui, None, "Convert…", "").clicked() {
                if ids.len() > 1 {
                    let t = crate::engine::convert::TARGETS[0];
                    self.resp.convert.extend(ids.iter().map(|id| (*id, t.to_string())));
                } else {
                    self.resp.convert_dialog = Some(a.id);
                }
            }
            if menu::row(ui, None, "Compress…", "").clicked() {
                self.resp.compress = Some(a.id);
            }
            ui.separator();
            if menu::row(ui, Some(Glyph::Cross), "Remove from project", "Delete").clicked() {
                self.resp.remove.extend(ids.iter().copied());
            }
        });
    }

    /// Root 2 - "Browse": Recent, and the folders the user linked, straight from disk.
    fn global(&mut self, ui: &mut egui::Ui) {
        // the user's standard folders: always there, browsable, never unlinked (not in settings)
        let known: Vec<_> = known_folders().iter().map(|(n, f)| (f.clone(), false, Some(n.to_string()))).collect();
        self.dirs(ui, &known, 0);
        self.recent(ui, 0);
        let linked: Vec<_> = self.project.linked_folders.iter().map(|f| (f.clone(), true, None)).collect();
        self.dirs(ui, &linked, 0);
        if linked.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(indent(0) + ARROW);
                ui.weak("(no linked folders - right-click ▸ Link folder…)");
            });
        }
    }

    /// Recent files, from settings.json - everything opened recently, across every project.
    fn recent(&mut self, ui: &mut egui::Ui, depth: usize) {
        let h = ROW_H * self.state.zoom;
        let palette = self.palette;
        let mut slot = egui::Rect::NOTHING;
        let (r, _) = row(ui, egui::Id::new("recent_row"), (), false, None, |ui| {
            ui.add_space(indent(depth));
            slot = ui.allocate_exact_size(egui::vec2(ARROW, h), egui::Sense::hover()).0;
            let (rect, _) = ui.allocate_exact_size(egui::vec2(h * 16.0 / 9.0, h), egui::Sense::hover());
            paint_art(ui, rect, Art::Icon(Glyph::Clock), palette);
            ui.label("Recent");
        });
        // any click toggles; the 2nd click of a double-click is skipped so a double-click still toggles
        let r = r.on_hover_text("Files opened recently, across every project");
        if r.clicked() && !r.double_clicked() {
            self.flip("recent");
        }
        self.paint_arrow(ui, slot, self.is_open("recent", false));
        if !self.is_open("recent", false) {
            return;
        }
        let (q, kind, label) = (self.state.search.clone(), self.state.kind_filter, self.state.label_filter);
        let paths: Vec<String> = self
            .settings
            .recent_assets
            .iter()
            .filter(|r| recent_matches(r, &q, kind, label))
            .map(|r| r.path.clone())
            .collect();
        if paths.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(indent(depth + 1) + ARROW);
                ui.weak("(none)");
            });
            return;
        }
        self.files(ui, depth + 1, &paths, true);
    }

    /// Folders on disk: (path, linked root, display name). Rows in the list; cards in the gallery, with
    /// each open one's contents following the grid under its name.
    fn dirs(&mut self, ui: &mut egui::Ui, list: &[(String, bool, Option<String>)], depth: usize) {
        if self.state.view == 1 {
            let w = TILE * self.state.zoom;
            let mut open = Vec::new();
            tile_grid(ui, indent(depth) + ARROW, list, w, |ui, (p, root, label)| {
                if self.dir_head(ui, p, depth, *root, label.as_deref()) {
                    open.push((p.clone(), label.clone()));
                }
            });
            for (p, label) in open {
                self.caption(ui, depth, label.as_deref().unwrap_or(dir_name(&p)));
                self.dir_body(ui, &p, depth + 1);
            }
        } else {
            for (p, root, label) in list {
                if self.dir_head(ui, p, depth, *root, label.as_deref()) {
                    self.dir_body(ui, p, depth + 1);
                }
            }
        }
    }

    /// One folder on disk's row/card and menu; true = open. `root` marks a linked folder - Refresh /
    /// Unlink live in its menu. `label` overrides the folder's own name (a built-in root redirected
    /// elsewhere still reads "Videos").
    fn dir_head(&mut self, ui: &mut egui::Ui, path: &str, depth: usize, root: bool, label: Option<&str>) -> bool {
        let key = dir_key(path);
        let name = label.unwrap_or(dir_name(path)).to_string();
        let r = self.folder_item(ui, Pick::Path(path.to_string()), &key, &name, depth, false, true, None);
        menu::context(&r, |ui| {
            if menu::row(ui, None, "Refresh", "").clicked() {
                self.state.dirs.retain(|(p, _)| !p.starts_with(path));
            }
            if menu::row(ui, Some(Glyph::Folder), crate::paths::per_os!("Reveal in Explorer", "Reveal in Finder"), "").clicked() {
                #[cfg(windows)]
                let _ = std::process::Command::new("explorer").arg(path).spawn();
                #[cfg(target_os = "macos")]
                crate::mac::workspace::open(path);
            }
            // the folder (every folder in the selection, when this one is part of it) becomes a bin
            if menu::row(ui, Some(Glyph::ImportArrow), "Import folder as bin", "")
                .on_hover_text("Links it to the Library at once; files become assets when you use them")
                .clicked()
            {
                let sel = &self.state.sel_paths;
                let dirs = if sel.iter().any(|p| p == path) { sel.clone() } else { vec![path.to_string()] };
                self.resp.open_paths.extend(dirs.iter().filter(|p| std::path::Path::new(p).is_dir()).map(PathBuf::from));
            }
            if root && menu::row(ui, Some(Glyph::Cross), "Unlink folder", "").clicked() {
                self.ops.push(LibOp::UnlinkFolder(path.to_string()));
                *self.op_start = true;
            }
        });
        r.on_hover_text(path);
        self.is_open(&key, false)
    }

    /// An open folder on disk: its subfolders, then its files.
    fn dir_body(&mut self, ui: &mut egui::Ui, path: &str, depth: usize) {
        let Some(entries) = self.listing(path) else {
            ui.horizontal(|ui| {
                ui.add_space(indent(depth) + ARROW);
                ui.weak("(folder unavailable)");
            });
            return;
        };
        if entries.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(indent(depth) + ARROW);
                ui.weak("(empty)");
            });
        }
        let subs: Vec<(String, bool, Option<String>)> =
            entries.iter().filter(|(_, d)| *d).map(|(p, _)| (p.clone(), false, None)).collect();
        self.dirs(ui, &subs, depth);
        let files: Vec<String> = entries.into_iter().filter(|(_, d)| !*d).map(|(p, _)| p).collect();
        self.files(ui, depth, &files, false);
    }

    /// One level of a folder, read the first time the node is expanded and cached until Refresh.
    /// ponytail: a blocking read_dir on the UI thread, one level per expansion - an eager recursive walk
    /// of a media drive would hang the editor. Upgrade: scan on a worker + mpsc, like media/waveform.rs.
    fn listing(&mut self, path: &str) -> Option<Vec<(String, bool)>> {
        if let Some((_, v)) = self.state.dirs.iter().find(|(p, _)| p.as_str() == path) {
            return v.clone();
        }
        let v = scan_dir(path);
        self.state.dirs.push((path.to_string(), v.clone()));
        v
    }

    /// A run of files that are not in the project. `recent` shows their folder and Recent label colour.
    fn files(&mut self, ui: &mut egui::Ui, depth: usize, paths: &[String], recent: bool) {
        if self.state.view == 1 {
            let w = TILE * self.state.zoom;
            tile_grid(ui, indent(depth) + ARROW, paths, w, |ui, p| self.file_tile(ui, p, recent));
        } else {
            for p in paths {
                self.file(ui, p, depth, recent);
            }
        }
    }

    /// Colour label of a recent file, if it has one.
    fn recent_tint(&self, path: &str) -> Option<egui::Color32> {
        let r = self.settings.recent_assets.iter().find(|r| r.path.eq_ignore_ascii_case(path))?;
        (r.label != 0).then(|| lbl_color(self.labels, r.label, self.palette))
    }

    /// One media file on disk: thumbnail, name, kind. Single click previews it, double click imports it.
    fn file(&mut self, ui: &mut egui::Ui, path: &str, depth: usize, recent: bool) {
        if !path_matches(path, &self.state.search, self.state.kind_filter) {
            return;
        }
        let selected = self.state.sel_paths.iter().any(|p| p == path);
        let tint = if recent { self.recent_tint(path) } else { None };
        let (name, dir) = split_path(path);
        let (name, dir) = (name.to_string(), dir.to_string());
        let (palette, thumbs, h) = (self.palette, &mut *self.thumbs, ROW_H * self.state.zoom);
        let id = egui::Id::new(("file", depth, recent, path));
        let payload = drag_payload(self.state, Pick::Path(path.to_string()));
        // a linked file's length: probed in the background, and only for rows on screen
        let dur = (self.linked_rows && matches!(ext_class(path), 1 | 2) && row_visible(ui, h))
            .then(|| match self.state.linked.duration(path) {
                None => "…".to_string(),
                Some(Some(d)) => duration_text(d),
                Some(None) => " - ".to_string(),
            });
        let (r, _) = row(ui, id, payload, selected, None, |ui| {
            ui.add_space(indent(depth) + ARROW);
            if let Some(c) = tint {
                let (bar, _) = ui.allocate_exact_size(egui::vec2(3.0, h), egui::Sense::hover());
                ui.painter().rect_filled(bar, 1.0, c);
            }
            row_art(ui, thumbs, path, palette, h);
            match tint {
                Some(c) => ui.label(RichText::new(&name).color(c)),
                None => ui.label(&name),
            };
            ui.weak(kind_tag_for_class(ext_class(path)));
            if let Some(d) = &dur {
                ui.weak(d);
            }
            if recent {
                ui.add(egui::Label::new(RichText::new(&dir).weak().small()).truncate());
            }
        });
        self.file_click(ui, &r, path, recent);
        r.on_hover_text(path);
    }

    fn file_tile(&mut self, ui: &mut egui::Ui, path: &str, recent: bool) {
        if !path_matches(path, &self.state.search, self.state.kind_filter) {
            return;
        }
        let selected = self.state.sel_paths.iter().any(|p| p == path);
        let tint = if recent { self.recent_tint(path) } else { None };
        let class = ext_class(path);
        let w = TILE * self.state.zoom;
        let art = if tile_visible(ui, w, self.state.zoom) {
            file_art(ui, self.thumbs, path, (w * 0.56 * 2.0) as u32)
        } else {
            Art::Icon(fallback_glyph(class))
        };
        let name = split_path(path).0.to_string();
        let id = egui::Id::new(("file_tile", recent, path));
        let payload = drag_payload(self.state, Pick::Path(path.to_string()));
        let tint = tint.unwrap_or(self.palette.text);
        let (r, _) =
            tile(ui, id, payload, selected, kind_tag_for_class(class), &name, tint, self.palette, art, w, None);
        self.file_click(ui, &r, path, recent);
        r.on_hover_text(path);
    }

    /// Select on a single click, play in Source on a double click, plus the file menu (the bulk verbs
    /// import first; pins, labels, tags via Info… and the recent list live here, in "Browse").
    fn file_click(&mut self, ui: &egui::Ui, r: &egui::Response, path: &str, recent: bool) {
        self.hit(ui, r, Pick::Path(path.to_string()), path);
        // selected folders ride in sel_paths too - the file verbs skip them
        let paths: Vec<String> = if self.state.sel_paths.iter().any(|p| p == path) {
            self.state.sel_paths.iter().filter(|p| !std::path::Path::new(p).is_dir()).cloned().collect()
        } else {
            vec![path.to_string()]
        };
        let pinned = self.settings.recent_assets.iter().any(|r| r.path.eq_ignore_ascii_case(path) && r.pinned);
        let label =
            self.settings.recent_assets.iter().find(|r| r.path.eq_ignore_ascii_case(path)).map_or(0, |r| r.label);
        let (labels, palette) = (self.labels, self.palette);
        let first = paths.first().map_or(path, String::as_str);
        menu::context(&r, |ui| {
            if paths.len() > 1 {
                ui.weak(format!("{} selected", paths.len()));
            }
            if menu::row(ui, Some(Glyph::PlayRect), "Open in Source", "").clicked() {
                self.resp.source = Some((PathBuf::from(first), None, false));
            }
            if place_verbs(ui, self.resp) {
                self.resp.add_paths.extend(paths.iter().map(PathBuf::from));
            }
            ui.separator();
            if self.linked_rows {
                if menu::row(ui, Some(Glyph::ImportArrow), "Add to the project", "").clicked() {
                    self.resp.import_paths.extend(paths.iter().map(PathBuf::from));
                }
            } else if menu::row(ui, Some(Glyph::ImportArrow), "Add to the project", "").clicked() {
                self.resp.open_paths.extend(paths.iter().map(PathBuf::from));
                // a folder selected alongside comes in as a bin
                let sel = self.state.sel_paths.iter().filter(|p| std::path::Path::new(p).is_dir());
                self.resp.open_paths.extend(sel.map(PathBuf::from));
            }
            if menu::row(ui, Some(Glyph::Folder), crate::paths::per_os!("Reveal in Explorer", "Reveal in Finder"), "").clicked() {
                crate::contextmenu::reveal(std::path::Path::new(&first));
            }
            if !recent {
                return;
            }
            ui.separator();
            if menu::row(ui, Some(Glyph::Notepad), "Info…", "").on_hover_text("Tags").clicked() {
                self.state.info = Some(Pick::Path(path.to_string()));
            }
            if menu::check(ui, pinned, "Pinned", "").clicked() {
                *self.rec = Some(RecOp::Pin(path.to_string()));
            }
            match label_menu(ui, label, labels, palette) {
                Some(LabelPick::Set(l)) => *self.rec = Some(RecOp::Label(path.to_string(), l)),
                Some(LabelPick::Edit) => self.resp.edit_labels = true,
                None => {}
            }
            if menu::row(ui, Some(Glyph::Cross), "Remove from recent", "").clicked() {
                *self.rec = Some(RecOp::Remove(path.to_string()));
            }
        });
    }
}

// ---------- reusable things (bottom of the Project view) ----------

enum RecOp {
    Pin(String),
    Label(String, u8),
    Remove(String),
}

const CLEAR_RECENT: &str = "Clear the whole recent list? Pins, labels and tags are lost (no undo).";

/// A painted icon the size of a text label, for the rows that are not files.
fn glyph(ui: &mut egui::Ui, g: Glyph, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 14.0), egui::Sense::hover());
    draw_glyph(ui.painter(), rect, g, palette.text_dim);
}

/// One reusable thing the project already holds: a node graph (the Gallery has no card for those).
enum Reuse {
    /// Index into `Settings::effect_presets` holding a saved node graph.
    Preset(usize),
    /// A clip that renders from a node graph.
    Graph(Id),
}

/// The reusable section, read straight off the project and settings.json each frame.
/// ponytail: linear scans, same as the old Presets pane - the lists are short.
fn reuse_sections(project: &Project, settings: &Settings) -> Vec<(&'static str, Vec<Reuse>)> {
    // uses_graph, not graph.is_some(): a bare Input->Output pass-through is not worth reusing, and
    // since the node editor became opt-in it no longer means the clip renders from a graph
    let mut graphs: Vec<Reuse> =
        project.all_clips().filter(|(_, c)| c.uses_graph()).map(|(_, c)| Reuse::Graph(c.id)).collect();
    graphs.extend(
        settings.effect_presets.iter().enumerate().filter(|(_, p)| p.is_graph()).map(|(i, _)| Reuse::Preset(i)),
    );
    vec![("Node graphs", graphs)]
}

/// (name, kind tag, icon, drag payload) of one reusable item.
fn reuse_face(item: &Reuse, project: &Project, settings: &Settings) -> (String, &'static str, Glyph, DragPayload) {
    let name = match *item {
        Reuse::Preset(i) => settings.effect_presets.get(i).map(|p| p.name.clone()),
        Reuse::Graph(id) => project.clip(id).map(|c| c.name.clone()),
    }
    .unwrap_or_default();
    (name.clone(), "Graph", Glyph::Nodes, DragPayload::Template(name))
}

/// What a click on a reusable item asks the app to do.
fn reuse_pick(item: &Reuse, resp: &mut LibraryResponse) {
    match *item {
        Reuse::Preset(i) => resp.apply_preset = Some(i),
        Reuse::Graph(id) => resp.copy_graph = Some(id),
    }
}

/// The reusable sections under the tree, in whichever view the toolbar selected. `pub(crate)`: also
/// drawn by `Pane::Presets` (`ui/app/panes.rs`), which repoints to this instead of its own deleted
/// `presets_ui.rs` list.
pub(crate) fn reuse_ui(
    ui: &mut egui::Ui,
    view: u8,
    kind_filter: u8,
    zoom: f32,
    project: &Project,
    settings: &Settings,
    palette: &Palette,
    resp: &mut LibraryResponse,
) {
    // these are files in the same list now, told apart by name and kind tag rather than by a heading,
    // and narrowed with the "Project" chip; every other chip is about media, so it hides them
    if !matches!(kind_filter, 0 | 7) {
        return;
    }
    for (title, items) in reuse_sections(project, settings) {
        let _ = title;
        if items.is_empty() {
            continue;
        }
        let mut draw = |ui: &mut egui::Ui, i: usize, item: &Reuse| {
            let (name, tag, icon, payload) = reuse_face(item, project, settings);
            let id = egui::Id::new((title, i));
            let r = if view == 1 {
                tile(ui, id, payload, false, tag, &name, palette.text, palette, Art::Icon(icon), TILE * zoom, None).0
            } else {
                row(ui, id, payload, false, None, |ui| {
                    glyph(ui, icon, palette);
                    ui.label(&name);
                    ui.weak(tag);
                })
                .0
            };
            if r.clicked() {
                reuse_pick(item, resp);
            }
        };
        if view == 1 {
            let indexed: Vec<(usize, &Reuse)> = items.iter().enumerate().collect();
            tile_grid(ui, 0.0, &indexed, TILE * zoom, |ui, &(i, item)| draw(ui, i, item));
        } else {
            for (i, item) in items.iter().enumerate() {
                draw(ui, i, item);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // ---- ws:forum-ui ----
    #[test]
    fn health_line_only_while_files_are_missing() {
        assert_eq!(super::health_text(0), None);
        assert_eq!(super::health_text(1).as_deref(), Some("1 file missing"));
        assert_eq!(super::health_text(3).as_deref(), Some("3 files missing"));
    }

    use super::*;
    use crate::model::Asset;

    fn asset(id: Id, kind: ClipKind, duration: f64) -> Asset {
        Asset {
            id,
            path: format!(r"C:\media\file{id}.mp4"),
            kind,
            duration,
            width: 320,
            height: 240,
            fps: 30.0,
            audio_streams: Vec::new(),
            codec: String::new(),
            folder: String::new(),
            tags: Vec::new(),
            label: 0,
            description: String::new(),
            rel_path: None,
            parent: None,
            range: None,
            effects: Vec::new(),
            html: None,
            proxy: None,
        }
    }

    #[test]
    fn split_path_cases() {
        assert_eq!(split_path(r"C:\Videos\clip.mp4"), ("clip.mp4", r"C:\Videos"));
        assert_eq!(split_path("/home/u/a.mov"), ("a.mov", "/home/u"));
        assert_eq!(split_path("a.mp4"), ("a.mp4", ""));
        assert_eq!(split_path(r"C:\x\"), ("", r"C:\x"));
    }

    #[test]
    fn kind_tags() {
        assert_eq!(kind_tag(ClipKind::Video), "V");
        assert_eq!(kind_tag(ClipKind::Audio), "A");
        assert_eq!(kind_tag(ClipKind::Image), "I");
    }

    #[test]
    fn search_matches_name_tags_and_description_but_not_the_folder() {
        let mut a = asset(1, ClipKind::Video, 5.0);
        a.tags = vec!["Drone".into()];
        a.description = "Sunset flyover".into();
        a.folder = "Footage/Day 1".into();
        assert!(matches_search(&a, ""));
        assert!(matches_search(&a, "FILE1"));
        assert!(matches_search(&a, "drone"));
        assert!(matches_search(&a, "sunset"));
        // the containing folder is NOT a match: searching a folder's name used to return everything
        // inside it, which is the opposite of narrowing
        assert!(!matches_search(&a, "day 1"));
        assert!(!matches_search(&a, "nope"));
        // and a file on disk matches on its name, not on any folder in its path
        assert!(path_matches(r"C:\pop\kick.wav", "kick", 0));
        assert!(!path_matches(r"C:\pop\kick.wav", "pop", 0));
        assert!(path_matches(r"C:\sfx\pop_01.wav", "pop", 0));
    }

    /// A search auto-expands the Global tree down to a match nested under a linked folder (without
    /// forcing open a branch that has none), and folding the box back to empty restores exactly what
    /// was open before the search started.
    #[test]
    fn search_expands_and_restores_the_disk_tree() {
        let root = r"C:\media".to_string();
        let sub = r"C:\media\clips".to_string();
        let hit = r"C:\media\clips\sunset.mp4".to_string();
        let mut state = LibraryState::default();
        // the tree as the user left it: the root open, its "clips" subfolder still closed
        state.flipped.push(dir_key(&root));
        state.dirs.push((root.clone(), Some(vec![(sub.clone(), true)])));
        state.dirs.push((sub.clone(), Some(vec![(hit.clone(), false)])));
        let mut project = Project::new();
        project.linked_folders.push(root.clone());
        let settings = Settings::default();

        // typing a match opens every ancestor down to the file
        state.search = "sunset".to_string();
        sync_search_expand(&mut state, &project, &settings);
        assert!(state.flipped.contains(&dir_key(&root)), "the root must stay open");
        assert!(state.flipped.contains(&dir_key(&sub)), "the matching subfolder must auto-open");
        assert_eq!(state.search_flipped, Some(vec![dir_key(&root)]), "the pre-search state is snapshotted once");

        // narrowing to no match never force-closes what the search opened, and never re-snapshots
        state.search = "nope".to_string();
        sync_search_expand(&mut state, &project, &settings);
        assert!(state.flipped.contains(&dir_key(&sub)), "auto-opened folders stay open while still searching");
        assert_eq!(state.search_flipped, Some(vec![dir_key(&root)]), "the original snapshot is not overwritten");

        // clearing the box restores exactly what was open before the search began
        state.search.clear();
        sync_search_expand(&mut state, &project, &settings);
        assert_eq!(state.flipped, vec![dir_key(&root)], "the tree is restored to its pre-search state");
        assert!(state.search_flipped.is_none());
    }

    #[test]
    fn kind_chips_incl_sfx_music() {
        assert!(matches_kind(ClipKind::Video, 5.0, 0));
        assert!(matches_kind(ClipKind::Video, 5.0, 1));
        assert!(!matches_kind(ClipKind::Video, 5.0, 2));
        // Short SFX: audio ≤ 10 s
        assert!(matches_kind(ClipKind::Audio, 3.0, 5));
        assert!(!matches_kind(ClipKind::Audio, 30.0, 5));
        assert!(!matches_kind(ClipKind::Video, 3.0, 5));
        // Music: audio > 10 s
        assert!(matches_kind(ClipKind::Audio, 30.0, 6));
        assert!(!matches_kind(ClipKind::Audio, 3.0, 6));
        // Sequences chip never matches assets
        assert!(!matches_kind(ClipKind::Video, 5.0, 4));
    }

    #[test]
    fn folder_filter_subtree() {
        assert!(folder_ok(None, "anything"));
        assert!(folder_ok(Some(""), ""));
        assert!(!folder_ok(Some(""), "F"));
        assert!(folder_ok(Some("F"), "F"));
        assert!(folder_ok(Some("F"), "F/Sub"));
        assert!(!folder_ok(Some("F"), "Fx"));
    }

    #[test]
    fn rename_folder_moves_assets() {
        let mut p = Project::new();
        p.add_folder("A/B");
        let id = p.add_asset(asset(0, ClipKind::Video, 5.0));
        p.asset_mut(id).unwrap().folder = "A/B".into();
        rename_folder(&mut p, "A", "Z");
        assert_eq!(p.asset(id).unwrap().folder, "Z/B");
        assert!(p.folder_names().iter().any(|f| f == "Z/B"));
    }

    #[test]
    fn recent_ext_class_and_filters() {
        assert_eq!(ext_class("a.mp4"), 1);
        assert_eq!(ext_class("a.WAV"), 2);
        assert_eq!(ext_class("a.png"), 3);
        assert_eq!(ext_class("a.xyz"), 0);
        let rec = RecentAsset { path: r"C:\m\clip.mp3".into(), tags: vec!["voice".into()], ..Default::default() };
        assert!(recent_matches(&rec, "", 0, 0));
        assert!(recent_matches(&rec, "voice", 2, 0));
        assert!(recent_matches(&rec, "", 5, 0)); // SFX chip = audio by extension
        assert!(!recent_matches(&rec, "", 1, 0));
        assert!(!recent_matches(&rec, "", 0, 3)); // label filter
    }

    #[test]
    fn recent_remove_flags_settings() {
        let mut s = Settings::default();
        s.touch_recent("a.mp4");
        s.touch_recent("b.mp4");
        let mut resp = LibraryResponse::default();
        recent_remove(&mut s, &mut resp, "a.mp4");
        assert!(resp.settings_changed);
        assert_eq!(s.recent_assets.len(), 1);
        // "Clear recent" is no longer this module's own synchronous rfd-backed helper - it now goes
        // through confirm::ask(ConfirmAction::ClearRecent) -> confirm::apply_to_settings, covered by
        // confirm.rs's own confirm_resolves_named_action test.
    }

    #[test]
    fn delete_sequence_removes_clips() {
        let mut p = Project::new();
        let seq = p.new_sequence("S", 1280, 720, 30.0);
        p.insert_sequence_clip(seq, 0.0, None);
        assert!(p.all_clips().any(|(_, c)| c.kind == ClipKind::Sequence));
        delete_sequence(&mut p, seq);
        assert!(p.sequences.is_empty());
        assert!(!p.all_clips().any(|(_, c)| c.kind == ClipKind::Sequence));
    }

    #[test]
    fn scan_dir_reports_unreadable_folders() {
        assert!(scan_dir(r"C:\does\not\exist\at\all").is_none());
        assert!(scan_dir(&std::env::temp_dir().to_string_lossy()).is_some());
    }

    #[test]
    fn folder_parents_are_implied() {
        assert_eq!(parent_of("A/B/C"), "A/B");
        assert_eq!(parent_of("A"), "");
        let mut p = Project::new();
        // an asset can sit in "A/B" without "A" ever being created
        let id = p.add_asset(asset(0, ClipKind::Video, 1.0));
        p.asset_mut(id).unwrap().folder = "A/B".into();
        assert_eq!(folder_tree_names(&p), vec!["A".to_string(), "A/B".to_string()]);
    }

    /// Every file gets a picture: the cached thumbnail when there is one, and a painted object when
    /// there is not - never a font character, which Segoe UI draws as a tofu box.
    #[test]
    fn every_file_kind_has_a_painted_fallback() {
        assert_eq!(fallback_glyph(ext_class("a.mp4")), Glyph::FilmStrip);
        assert_eq!(fallback_glyph(ext_class("a.wav")), Glyph::SpeakerOn);
        assert_eq!(fallback_glyph(ext_class("a.png")), Glyph::Camera);
        assert_eq!(fallback_glyph(ext_class("a.sedit")), Glyph::Layers);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts()); // size-diet: no default_fonts feature anymore
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                // no cache at all: every kind still gets its object
                assert_eq!(file_art(ui, &mut None, "a.mov", 32), Art::Icon(Glyph::FilmStrip));
                assert_eq!(file_art(ui, &mut None, "a.mp3", 32), Art::Icon(Glyph::SpeakerOn));
            });
        });
    }

    /// Ctrl adds and removes one item, Shift takes the range from the anchor, a plain click replaces.
    #[test]
    fn click_modifiers_build_the_selection() {
        let rows: Vec<(Pick, egui::Rect)> = (1..=4)
            .map(|i| {
                (Pick::Asset(i), egui::Rect::from_min_size(egui::pos2(0.0, i as f32 * 20.0), egui::vec2(100.0, 18.0)))
            })
            .collect();
        let mut s = LibraryState::default();
        apply_click(&mut s, &rows, &Pick::Asset(1), false, false);
        assert_eq!(s.sel_ids, vec![1]);
        assert_eq!(s.selected, Some(1), "a plain click moves the anchor");
        apply_click(&mut s, &rows, &Pick::Asset(3), true, false);
        assert_eq!(s.sel_ids, vec![1, 3], "ctrl adds");
        apply_click(&mut s, &rows, &Pick::Asset(3), true, false);
        assert_eq!(s.sel_ids, vec![1], "ctrl again removes");
        // the anchor is item 3 now, so the range runs 2..=3 - the anchor first, then display order
        apply_click(&mut s, &rows, &Pick::Asset(2), false, true);
        assert_eq!(s.sel_ids, vec![3, 2]);
        apply_click(&mut s, &rows, &Pick::Asset(1), false, true);
        assert_eq!(s.sel_ids, vec![3, 1, 2], "anchor, then the range top to bottom");
        assert_eq!(s.selected, Some(3), "shift leaves the anchor alone");
        apply_click(&mut s, &rows, &Pick::Asset(4), false, false);
        assert_eq!(s.sel_ids, vec![4], "a plain click replaces the whole set");
    }

    /// A write to `selected` from app.rs (import / reveal) collapses the multi-selection onto it; our
    /// own writes go through `set_anchor` and are left alone.
    #[test]
    fn app_writing_selected_collapses_the_selection() {
        let mut s =
            LibraryState { sel_ids: vec![1, 2, 3], selected: Some(1), seen_selected: Some(1), ..Default::default() };
        external_select(&mut s);
        assert_eq!(s.sel_ids, vec![1, 2, 3], "nothing changed: the set stands");
        s.selected = Some(9); // what app.rs does after open_or_import
        external_select(&mut s);
        assert_eq!(s.sel_ids, vec![9]);
    }

    /// A row that does not fit used to widen the parent Ui, so every row below it grew and its action
    /// button ended up outside the pane.
    #[test]
    fn rows_keep_a_constant_width() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts()); // size-diet: no default_fonts feature anymore
        let mut widths = Vec::new();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let pane = egui::Rect::from_min_size(ui.max_rect().min, egui::vec2(300.0, 4000.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                    for i in 0..30 {
                        let id = egui::Id::new(("t", i));
                        let (r, _) = row(ui, id, DragPayload::Template(String::new()), false, Some("Place"), |ui| {
                            ui.label("a template name far too long to ever fit into this narrow pane");
                        });
                        widths.push(r.rect.width());
                    }
                });
            });
        });
        let first = widths[0];
        assert!(first <= 300.0, "row wider than the pane: {first}");
        assert!(widths.iter().all(|w| (w - first).abs() < 1.0), "rows grew down the list: {widths:?}");
    }

    /// The inline rename/create field commits when it loses focus (it used to re-grab focus first, so
    /// `lost_focus()` could never fire and nothing was ever committed).
    #[test]
    fn inline_edit_commits_on_focus_loss() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts()); // size-diet: no default_fonts feature anymore
        let mut buf = "Footage".to_string();
        let mut out = None;
        // focus is moved inside the pass: done between passes it counts as "had focus last frame"
        let run = |steal: bool, buf: &mut String, out: &mut Option<String>| {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                if steal {
                    ctx.memory_mut(|m| m.request_focus(egui::Id::new("somewhere else")));
                }
                egui::CentralPanel::default().show(ctx, |ui| {
                    *out = inline_edit(ui, buf);
                });
            });
        };
        run(false, &mut buf, &mut out);
        assert!(out.is_none());
        run(false, &mut buf, &mut out);
        assert!(out.is_none(), "still editing while focused");
        run(true, &mut buf, &mut out);
        assert_eq!(out.as_deref(), Some("Footage"), "commits when focus moves away");
    }

    /// The filter/search strip renders as a toolbar: the search box sits inside it, a clear button
    /// empties the query, and the label chips come from the project's own labels.
    #[test]
    fn filter_toolbar_renders_and_clears() {
        let mut project = Project::new();
        let mut a = asset(0, ClipKind::Video, 5.0);
        a.path = r"C:\media\one.mp4".into();
        project.add_asset(a);
        project.labels.truncate(2);
        let mut settings = Settings::default();
        let palette = Palette::new(true, egui::Color32::WHITE);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts()); // size-diet: no default_fonts feature anymore
        let mut state = LibraryState { search: "one".into(), ..Default::default() };
        let mut search_rect = egui::Rect::NOTHING;
        for _ in 0..2 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut undo = |_: &Project| {};
                    show(ui, &mut state, &mut project, &mut settings, None, &palette, true, &mut undo);
                });
            });
            search_rect = ctx
                .data(|d| d.get_temp::<egui::Rect>(egui::Id::new("lib_search_rect")))
                .expect("the toolbar drew its search box");
        }
        assert!(search_rect.width() > 20.0, "search box has room: {search_rect:?}");
        assert!(search_rect.top() < 120.0, "the toolbar sits at the top of the panel: {search_rect:?}");
        // the label chips only offer the labels the project actually has
        let labels: Labels = project.labels.iter().map(|l| (l.name.clone(), l.color)).collect();
        assert_eq!(labels.len(), 2);
        assert_eq!(lbl_name(&labels, 1), project.labels[0].name);
        assert_eq!(lbl_name(&labels, 0), "None");
        assert_eq!(lbl_name(&labels, 9), "None", "out of range falls back");
        // clearing the search empties the field
        state.search.clear();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut undo = |_: &Project| {};
                show(ui, &mut state, &mut project, &mut settings, None, &palette, true, &mut undo);
            });
        });
        assert!(state.search.is_empty());
    }

    /// Rows are tinted with the project's label colour, and a recoloured label changes the tint.
    #[test]
    fn rows_use_the_project_label_colour() {
        let mut project = Project::new();
        let palette = Palette::new(true, egui::Color32::WHITE);
        project.labels[0].color = [1, 2, 3];
        let labels: Labels = project.labels.iter().map(|l| (l.name.clone(), l.color)).collect();
        assert_eq!(lbl_color(&labels, 1, &palette), egui::Color32::from_rgb(1, 2, 3));
        // 0 / unknown fall back to the dim "no label" colour
        assert_eq!(lbl_color(&labels, 0, &palette), label_color(0, &palette));
        assert_eq!(lbl_color(&labels, 250, &palette), label_color(250, &palette));
    }

    /// Headless with a thumbnail cache attached: rows still lay out (no decode is required).
    #[test]
    fn rows_lay_out_with_a_thumb_cache() {
        let mut project = Project::new();
        let mut a = asset(0, ClipKind::Video, 5.0);
        a.path = r"C:\media\one.mp4".into();
        project.add_asset(a);
        let mut settings = Settings::default();
        let palette = Palette::new(true, egui::Color32::WHITE);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts()); // size-diet: no default_fonts feature anymore
        let mut cache = ThumbCache::new(ctx.clone(), crate::media::Backend::Ffmpeg);
        let mut state = LibraryState::default();
        for _ in 0..2 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut undo = |_: &Project| panic!("no undo without edits");
                    let r =
                        show(ui, &mut state, &mut project, &mut settings, Some(&mut cache), &palette, true, &mut undo);
                    assert!(!r.edited && !r.edit_labels);
                });
            });
        }
    }

    /// The trailing action button must stay inside the pane at any width (it used to be pushed off the
    /// right edge once the path/tag labels were long). Was exercised through the now-deleted
    /// `templates_section`; calls `row()` - the shared primitive it used - directly instead, preserving
    /// the same regression coverage.
    #[test]
    fn action_button_stays_inside_the_pane() {
        let long_name = "a template with a name that keeps going and going".to_string();
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts()); // size-diet: no default_fonts feature anymore
        for w in [180.0_f32, 260.0, 420.0] {
            let (mut right, mut pane_right) = (f32::NAN, f32::NAN);
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let pane = egui::Rect::from_min_size(ui.max_rect().min, egui::vec2(w, 600.0));
                    pane_right = pane.right();
                    ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                        let id = egui::Id::new(("template", 0));
                        row(ui, id, DragPayload::Template(long_name.clone()), false, Some("Place"), |ui| {
                            ui.label(&long_name);
                        });
                        right = ui.ctx().data(|d| d.get_temp(egui::Id::new("row_btn_right")).unwrap_or(f32::NAN));
                    });
                });
            });
            assert!(right <= pane_right + 1.0, "the Place button overflows a {w}px pane: right={right}");
        }
    }

    /// `tile()`'s trailing button (gallery-view "Add") must stay inside the tile's own width - same
    /// reserved-slot idea as `row()`'s button, so a long name can't push it off the tile's right edge.
    #[test]
    fn tile_button_stays_inside_the_tile() {
        let palette = Palette::new(true, egui::Color32::WHITE);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts()); // size-diet: no default_fonts feature anymore
        let long_name = "a very long asset name that keeps going and going and going.mp4";
        let (mut tile_left, mut btn_right) = (f32::NAN, f32::NAN);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let (r, _) = tile(
                    ui,
                    egui::Id::new("t"),
                    DragPayload::Template(String::new()),
                    true,
                    "V",
                    long_name,
                    egui::Color32::WHITE,
                    &palette,
                    Art::Icon(Glyph::FilmStrip),
                    TILE,
                    Some("Add"),
                );
                tile_left = r.rect.left();
                btn_right = ui.ctx().data(|d| d.get_temp(egui::Id::new("tile_btn_right")).unwrap_or(f32::NAN));
            });
        });
        assert!(
            btn_right <= tile_left + TILE + 1.0,
            "the Add button overflows the tile: right={btn_right}, tile edge={}",
            tile_left + TILE
        );
    }

    /// Rect of the painted text `label` in a frame's shapes (None when it was never drawn).
    fn text_rect(shapes: &[egui::epaint::ClippedShape], label: &str) -> Option<egui::Rect> {
        shapes.iter().find_map(|c| match &c.shape {
            egui::epaint::Shape::Text(t) if t.galley.text().contains(label) => Some(t.visual_bounding_rect()),
            _ => None,
        })
    }

    /// A press + release at `at`.
    fn click_at(input: &mut egui::RawInput, at: egui::Pos2) {
        input.events.push(egui::Event::PointerMoved(at));
        for pressed in [true, false] {
            input.events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
        }
    }

    /// Headless: both sub-tabs lay out with folders, sequences, templates and a selected asset,
    /// reporting nothing when nothing was clicked.
    #[test]
    fn show_headless() {
        let mut project = Project::new();
        for (i, kind) in [ClipKind::Video, ClipKind::Audio, ClipKind::Image].iter().enumerate() {
            let mut a = asset(0, *kind, 12.5 * i as f64);
            a.path = format!(r"C:\media\file{i}.mp4");
            a.tags = vec!["tag".into()];
            a.label = (i % 3) as u8;
            project.add_asset(a);
        }
        project.add_folder("Footage/Day 1");
        project.new_sequence("Intro", 1280, 720, 30.0);
        project.linked_folders.push(r"C:\does\not\exist".into());
        let mut settings = Settings::default();
        settings.touch_recent(r"C:\media\old.mp4");
        settings.touch_recent(r"D:\clips\new.mov");
        settings.recent_assets[0].pinned = true;
        settings.recent_assets[0].label = 2;
        settings.templates.push(crate::settings::Template { name: "Intro pack".into(), json: "{}".into() });
        let palette = Palette::new(true, egui::Color32::WHITE);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts()); // size-diet: no default_fonts feature anymore
        for tab in [0, 1] {
            let mut state = LibraryState { tab, selected: Some(project.assets[1].id), ..Default::default() };
            for _ in 0..2 {
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let mut undo = |_: &Project| panic!("no undo without edits");
                        let r = show(ui, &mut state, &mut project, &mut settings, None, &palette, true, &mut undo);
                        assert!(!r.import && !r.edited && !r.settings_changed);
                        assert!(r.add_to_timeline.is_empty() && r.open_paths.is_empty() && r.remove.is_empty());
                        assert!(r.convert.is_empty() && r.open_sequence.is_none() && r.place_template.is_empty());
                    });
                });
            }
            assert_eq!(state.tab, tab);
            // app.rs's write to `selected` became the whole selection
            assert_eq!(state.sel_ids, vec![project.assets[1].id]);
            // the linked folder is collapsed: nothing was read from disk
            assert!(state.dirs.is_empty(), "collapsed linked folders must not be scanned");
        }
    }

    /// Global browses one level at a time: expanding a node reads that directory and nothing else, and
    /// a single click on a file selects it and shows it in the Source monitor, paused.
    #[test]
    fn linked_folders_are_read_one_level_per_expansion() {
        let root = std::env::temp_dir().join(format!("se_lib_fs_{}", std::process::id()));
        let sub = root.join("sub");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(root.join("a.mp4"), b"x").unwrap();
        std::fs::write(sub.join("b.mp4"), b"x").unwrap();
        std::fs::write(root.join("notes.txt"), b"x").unwrap();
        let (root, sub) = (root.to_string_lossy().into_owned(), sub.to_string_lossy().into_owned());

        let mut project = Project::new();
        project.linked_folders.push(root.clone());
        let mut settings = Settings::default();
        let palette = Palette::new(true, egui::Color32::WHITE);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts()); // size-diet: no default_fonts feature anymore
        let mut state = LibraryState { tab: 1, ..Default::default() };
        let mut run = |state: &mut LibraryState, project: &mut Project, click: Option<egui::Pos2>| {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 1200.0))),
                ..Default::default()
            };
            if let Some(pos) = click {
                click_at(&mut input, pos);
            }
            let mut got = None;
            let out = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut undo = |_: &Project| {};
                    let r = show(ui, state, project, &mut settings, None, &palette, false, &mut undo);
                    got = r.source;
                });
            });
            (out.shapes, got)
        };

        // collapsed: the linked folder is listed but never read
        run(&mut state, &mut project, None);
        assert!(state.dirs.is_empty(), "a collapsed folder must not be scanned");

        // expanding the root reads exactly one level
        state.flipped.push(dir_key(&root));
        run(&mut state, &mut project, None);
        let listed = |state: &LibraryState, p: &str| {
            state.dirs.iter().find(|(k, _)| k == p).map(|(_, v)| v.clone().unwrap_or_default())
        };
        let top = listed(&state, &root).expect("the root was read");
        assert_eq!(top.len(), 2, "only the sub-folder and the media file: {top:?}");
        assert!(top[0].1 && top[0].0 == sub, "folders come first: {top:?}");
        assert!(listed(&state, &sub).is_none(), "a collapsed sub-folder must not be scanned");

        // and expanding the sub-folder reads the next one
        state.flipped.push(dir_key(&sub));
        let (shapes, _) = run(&mut state, &mut project, None);
        assert_eq!(listed(&state, &sub).map(|v| v.len()), Some(1));

        // a single click on the file only selects it - Source is a double-click
        let at = text_rect(&shapes, "a.mp4").expect("the file row was drawn").center();
        let (_, previewed) = run(&mut state, &mut project, Some(at));
        let file = std::path::Path::new(&root).join("a.mp4");
        assert_eq!(previewed, None, "a single click does not open Source");
        assert_eq!(state.sel_path.as_deref(), file.to_str());
        assert_eq!(state.sel_paths.len(), 1);

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A folder row is ONE hit target: a double-click on its icon or on its name opens / closes it, and
    /// a single click on the arrow toggles it (without selecting). Regression: the arrow was its own
    /// widget and the name a selectable label that swallowed the double-click.
    #[test]
    fn folder_row_double_click_anywhere_and_arrow_click_toggle() {
        let mut project = Project::new();
        project.add_folder("Footage/Day 1");
        let mut settings = Settings::default();
        let palette = Palette::new(true, egui::Color32::WHITE);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        let mut state = LibraryState::default();
        let mut t = 0.0;
        // one frame with `clicks` press+releases at `at`, 0.1 s apart (two = a double-click)
        let mut run = |state: &mut LibraryState, at: Option<egui::Pos2>, clicks: usize| {
            let mut shapes = Vec::new();
            for _ in 0..clicks.max(1) {
                t += 0.1;
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 800.0))),
                    time: Some(t),
                    ..Default::default()
                };
                if let (Some(p), true) = (at, clicks > 0) {
                    click_at(&mut input, p);
                }
                shapes = ctx
                    .run(input, |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let mut undo = |_: &Project| {};
                            show(ui, state, &mut project, &mut settings, None, &palette, false, &mut undo);
                        });
                    })
                    .shapes;
            }
            t += 2.0; // the next gesture is never part of this one's double-click
            shapes
        };
        let shapes = run(&mut state, None, 0);
        let name = text_rect(&shapes, "Footage").expect("the folder row was drawn");
        assert!(text_rect(&shapes, "Day 1").is_some(), "project folders start open");
        let (label, icon) = (name.center(), egui::pos2(name.left() - 12.0, name.center().y));
        let arrow = egui::pos2(8.0 + indent(0) + ARROW / 2.0, name.center().y); // panel margin + indent
                                                                                // the old gap between the arrow widget and the row was dead, and a double-click on the arrow
                                                                                // flipped it twice (= nothing)
        let gap = egui::pos2(arrow.x + ARROW / 2.0 + 3.0, name.center().y);
        for (at, what) in [(icon, "icon"), (label, "name"), (gap, "gap after the arrow"), (arrow, "arrow")] {
            let shapes = run(&mut state, Some(at), 2);
            assert!(text_rect(&shapes, "Day 1").is_none(), "double-click on the {what} closes the folder");
            let shapes = run(&mut state, Some(at), 2);
            assert!(text_rect(&shapes, "Day 1").is_some(), "double-click on the {what} opens it again");
        }
        state.sel_folders.clear();
        let shapes = run(&mut state, Some(arrow), 1);
        assert!(text_rect(&shapes, "Day 1").is_none(), "a click on the arrow closes it");
        assert!(state.sel_folders.is_empty(), "the arrow toggles without selecting");
        let shapes = run(&mut state, Some(arrow), 1);
        assert!(text_rect(&shapes, "Day 1").is_some(), "and a second click opens it");
    }

    /// The zoom scales both views and is clamped; a fresh state reads as 1.
    #[test]
    fn zoom_scales_and_clamps() {
        let mut project = Project::new();
        let mut settings = Settings::default();
        let palette = Palette::new(true, egui::Color32::WHITE);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts()); // size-diet: no default_fonts feature anymore
        let mut state = LibraryState { zoom: 99.0, ..Default::default() };
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut undo = |_: &Project| {};
                show(ui, &mut state, &mut project, &mut settings, None, &palette, false, &mut undo);
            });
        });
        assert_eq!(state.zoom, ZOOM_MAX, "an out-of-range zoom is clamped");
        let mut state = LibraryState::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut undo = |_: &Project| {};
                show(ui, &mut state, &mut project, &mut settings, None, &palette, false, &mut undo);
            });
        });
        assert_eq!(state.zoom, 1.0, "a default state reads as 1");
        assert!(TILE * ZOOM_MAX > TILE && ROW_H * ZOOM_MAX > ROW_H);
    }

    /// The reusable sections under the tree: effects in use, saved presets, node graphs and saved
    /// adjustment layers, each handing the right intent back to the app.
    /// Regression: a gallery must drop to a second row instead of running off to the right forever.
    /// `horizontal_wrapped` cannot be trusted here on its own - a drag source's size is not known until
    /// after its contents are drawn, so the wrap test can pass every time and the row never ends.
    #[test]
    fn gallery_wraps_into_a_grid() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts()); // size-diet: no default_fonts feature anymore
        let mut ys = Vec::new();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let pane = egui::Rect::from_min_size(ui.max_rect().min, egui::vec2(260.0, 4000.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        tile_grid(ui, 0.0, &(0..8).collect::<Vec<usize>>(), TILE, |ui, &i| {
                            let (r, _) = tile(
                                ui,
                                egui::Id::new(("g", i)),
                                DragPayload::Template(String::new()),
                                false,
                                "V",
                                "clip",
                                egui::Color32::WHITE,
                                &Palette::new(true, egui::Color32::WHITE),
                                Art::Icon(Glyph::FilmStrip),
                                TILE,
                                None,
                            );
                            ys.push(r.rect.top());
                        });
                    });
                });
            });
        });
        let rows: std::collections::BTreeSet<i32> = ys.iter().map(|y| y.round() as i32).collect();
        assert!(rows.len() > 1, "8 tiles in a 260px pane must wrap to more than one row: {ys:?}");
    }

    #[test]
    fn reuse_sections_list_what_the_project_holds() {
        let mut project = Project::new();
        project.tracks[0].clips.push(crate::model::Clip::new(7, ClipKind::Video, "v", 0.0, 4.0));
        project.tracks[0].clips[0].effects.push(crate::model::Effect::new(EffectKind::Blur));
        let adj = project.add_adjustment_clip(0.0, 2.0);
        // a real effect first: ensure_graph on an empty stack yields a bare Input->Output pass-through,
        // which uses_graph() (rightly) does not count as a graph worth reusing
        if let Some(c) = project.clip_mut(adj) {
            c.effects.push(crate::model::Effect::new(EffectKind::Blur));
        }
        project.ensure_graph(adj);
        let mut settings = Settings::default();
        settings.touch_recent(r"C:\media\old.mp4");
        settings.effect_presets.push(crate::settings::EffectPreset { name: "Look".into(), json: "[]".into() });
        settings
            .effect_presets
            .push(crate::settings::EffectPreset { name: "Graph".into(), json: "{\"nodes\":[]}".into() });
        settings.templates.push(crate::engine::presets::capture_template("Grade", &project, &[adj]));

        let counts: Vec<(&str, usize)> =
            reuse_sections(&project, &settings).iter().map(|(t, v)| (*t, v.len())).collect();
        assert_eq!(counts, vec![("Node graphs", 2)], "only what the Gallery has no card for");

        let palette = Palette::new(true, egui::Color32::WHITE);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts()); // size-diet: no default_fonts feature anymore
        for view in [0, 1] {
            let mut state = LibraryState { view, ..Default::default() };
            let mut titles = Vec::new();
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 1600.0))),
                    ..Default::default()
                };
                let out = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let mut undo = |_: &Project| panic!("no undo without edits");
                        let r = show(ui, &mut state, &mut project, &mut settings, None, &palette, false, &mut undo);
                        assert!(r.add_effect.is_none() && r.apply_preset.is_none() && r.copy_graph.is_none());
                    });
                });
                // the section headings are gone on purpose: these are files in the same list now, so
                // assert on the ITEMS instead, and that no heading came back
                titles = ["Sequences", "Templates", "Effects", "Node graphs", "Adjustment layers"]
                    .iter()
                    .filter(|t| text_rect(&out.shapes, t).is_some())
                    .copied()
                    .collect();
                assert!(text_rect(&out.shapes, "Graph").is_some(), "view {view} lists the saved graph as a file");
                assert!(
                    text_rect(&out.shapes, "Look").is_none() && text_rect(&out.shapes, "Blur").is_none(),
                    "view {view}: effects and looks are Gallery cards, not repeated here"
                );
            }
            assert!(titles.is_empty(), "view {view} still draws section headings: {titles:?}");
        }

        // clicking each kind of item
        let mut resp = LibraryResponse::default();
        reuse_pick(&Reuse::Preset(1), &mut resp);
        reuse_pick(&Reuse::Graph(adj), &mut resp);
        assert_eq!(resp.apply_preset, Some(1));
        assert_eq!(resp.copy_graph, Some(adj));
        assert_eq!(reuse_face(&Reuse::Preset(1), &project, &settings).0, "Graph");
    }

    // ---- ws:media-library ----

    fn headless_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::test_fonts());
        ctx
    }

    fn tall(h: f32) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, h))),
            ..Default::default()
        }
    }

    /// An asset whose file is missing paints the Warning badge in its row (and only that asset).
    #[test]
    fn offline_asset_shows_the_warning_badge() {
        let mut project = Project::new();
        let gone = project.add_asset(asset(0, ClipKind::Video, 5.0));
        let mut b = asset(0, ClipKind::Video, 5.0);
        b.path = r"C:\media\other.mp4".into();
        let here = project.add_asset(b);
        let mut settings = Settings::default();
        let palette = Palette::new(true, egui::Color32::WHITE);
        let ctx = headless_ctx();
        let mut state = LibraryState::default();
        state.offline.insert(gone); // what media_sync::tick fills from Path::exists
        let _ = ctx.run(tall(900.0), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut undo = |_: &Project| {};
                show(ui, &mut state, &mut project, &mut settings, None, &palette, false, &mut undo);
            });
        });
        let badge =
            |id: Id| ctx.data(|d| d.get_temp::<bool>(egui::Id::new(("lib_offline_badge", id)))).unwrap_or(false);
        assert!(badge(gone), "the offline row paints its warning");
        assert!(!badge(here), "a present file has no badge");
        // the Warning glyph itself paints something (every_glyph_paints_a_picture covers the shape)
        assert_eq!(Glyph::from_name("warning"), Some(Glyph::Warning));
    }

    /// Only rows whose rect is inside the viewport ask the thumbnail cache for a picture: a short
    /// viewport over 200 assets requests a handful; a viewport tall enough for all of them requests all.
    #[test]
    fn culling_skips_thumbnail_requests_for_off_screen_rows() {
        let requests = |height: f32| -> u64 {
            let mut project = Project::new();
            for i in 0..200 {
                let mut a = asset(0, ClipKind::Video, 5.0);
                a.path = format!(r"C:\media\cull{i}.mp4");
                project.add_asset(a);
            }
            let mut settings = Settings::default();
            let palette = Palette::new(true, egui::Color32::WHITE);
            let ctx = headless_ctx();
            // Mf: a missing file fails on the worker without spawning 200 ffprobe children
            let mut cache = ThumbCache::new(ctx.clone(), crate::media::Backend::Mf);
            let mut state = LibraryState::default();
            for _ in 0..2 {
                let _ = ctx.run(tall(height), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let mut undo = |_: &Project| {};
                        show(ui, &mut state, &mut project, &mut settings, Some(&mut cache), &palette, false, &mut undo);
                    });
                });
            }
            cache.request_count.load(std::sync::atomic::Ordering::Relaxed)
        };
        let short = requests(520.0);
        let all = requests(6000.0);
        assert!(short > 0, "the visible rows still request their pictures");
        assert!(short < 100, "a short viewport must not request every row: {short} over two frames");
        assert!(all >= 400, "a viewport that shows every row requests every row: {all} over two frames");
    }

    /// Arrow keys walk the drawn order, Enter adds the selection, Delete removes it - and Space is
    /// left for Play/Pause (it used to add the selection to the timeline).
    #[test]
    fn keyboard_nav_moves_selection_and_deletes() {
        let mut state = LibraryState { visible: vec![10, 20, 30], ..Default::default() };
        assert_eq!(nav(&mut state, NavKey::Down), LibraryNav::default());
        assert_eq!((state.selected, state.sel_ids.clone()), (Some(10), vec![10]), "Down with nothing selected: first");
        nav(&mut state, NavKey::Down);
        assert_eq!(state.selected, Some(20));
        nav(&mut state, NavKey::Down);
        nav(&mut state, NavKey::Down);
        assert_eq!(state.selected, Some(30), "stops at the end");
        nav(&mut state, NavKey::Up);
        assert_eq!((state.selected, state.sel_ids.clone()), (Some(20), vec![20]));
        let r = nav(&mut state, NavKey::Open);
        assert_eq!(r.add_to_timeline, vec![20]);
        state.sel_ids = vec![20, 30]; // a wider selection: Enter/Delete act on all of it
        assert_eq!(nav(&mut state, NavKey::Open).add_to_timeline, vec![20, 30]);
        let r = nav(&mut state, NavKey::Delete);
        assert_eq!(r.remove, vec![20, 30]);
        assert!(state.sel_ids.is_empty() && state.selected.is_none(), "removed rows leave the selection");
        // an empty bin ignores the arrows
        let mut empty = LibraryState::default();
        nav(&mut empty, NavKey::Up);
        assert_eq!(empty.selected, None);

        // and the ctx-driven path consumes the real key events (so the timeline never sees them)
        let ctx = egui::Context::default();
        let mut state = LibraryState { visible: vec![1, 2], ..Default::default() };
        let mut input = egui::RawInput::default();
        for key in [egui::Key::ArrowDown, egui::Key::Enter, egui::Key::Space] {
            input.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            });
        }
        let mut got = LibraryNav::default();
        let _ = ctx.run(input, |ctx| {
            got = keyboard(&mut state, ctx);
            assert!(!ctx.input(|i| i.key_pressed(egui::Key::ArrowDown)), "the key was consumed");
            assert!(ctx.input(|i| i.key_pressed(egui::Key::Space)), "Space is left for Play/Pause");
        });
        assert_eq!(state.selected, Some(1));
        assert_eq!(got.add_to_timeline, vec![1], "Enter added once; Space added nothing");
    }

    /// Select, then the button under the list: the same as Enter. It is there (greyed) before anything is selected.
    #[test]
    fn add_to_timeline_button_places_the_selection() {
        let mut project = Project::new();
        let ids: Vec<Id> = (0..3)
            .map(|i| project.add_asset(crate::model::Asset { path: format!("C:/m/clip{i}.mp4"), ..asset(0, ClipKind::Video, 5.0) }))
            .collect();
        let (mut settings, mut state) = (Settings::default(), LibraryState::default());
        let mut pane = Pane::new(260.0, 400.0); // as narrow as beside the Preview at 1280
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        let at = text_rect(&shapes, "Add to Timeline").expect("drawn before a selection").center();
        let row = text_rect(&shapes, "clip1.mp4").unwrap().center();
        let click = |p| press(p, egui::PointerButton::Primary);
        let (_, r) = pane.step(&mut state, &mut project, &mut settings, click(at));
        assert!(r.add_to_timeline.is_empty(), "greyed");
        pane.step(&mut state, &mut project, &mut settings, click(row));
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        assert_eq!(text_rect(&shapes, "clip1.mp4").unwrap().center(), row, "the rows stay put");
        let (_, r) = pane.step(&mut state, &mut project, &mut settings, click(at));
        assert_eq!((r.add_to_timeline, r.place), (vec![ids[1]], PlaceAt::Playhead));
        assert_eq!(state.sel_ids, vec![ids[1]], "still selected");
        let end = text_rect(&shapes, "Append").unwrap();
        assert!(end.right() < 260.0);
        let (_, r) = pane.step(&mut state, &mut project, &mut settings, click(end.center()));
        assert_eq!((r.add_to_timeline, r.place), (vec![ids[1]], PlaceAt::End));
        // empty: Import is the thing to press
        let (shapes, _) = pane.step(&mut LibraryState::default(), &mut Project::new(), &mut settings, vec![]);
        assert!(text_rect(&shapes, "Add to Timeline").is_none());
    }

    /// The pointer resting over the Library does not swallow a Delete meant for the timeline's clips.
    #[test]
    fn delete_over_the_library_needs_a_selection() {
        let left = |state: &mut LibraryState| {
            let ctx = egui::Context::default();
            let (mut left, mut nav) = (false, LibraryNav::default());
            let _ = ctx.run(egui::RawInput { events: vec![key(egui::Key::Delete)], ..Default::default() }, |ctx| {
                nav = keyboard(state, ctx);
                left = ctx.input(|i| i.key_pressed(egui::Key::Delete));
            });
            (left, nav.remove)
        };
        assert_eq!(left(&mut LibraryState { visible: vec![1, 2], ..Default::default() }), (true, vec![]));
        assert_eq!(left(&mut LibraryState { sel_ids: vec![2], ..Default::default() }), (false, vec![2]));
        assert_eq!(left(&mut LibraryState { sel_folders: vec!["Bin".into()], ..Default::default() }), (false, vec![]));
    }

    /// A saved bin reproduces the exact filter it was saved from, search text included.
    #[test]
    fn smart_bin_save_and_apply_round_trips_filters() {
        let mut state = LibraryState {
            search: "sunset kind: unused".into(), // search text may contain the token words
            kind_filter: 2,
            label_filter: 3,
            unused_only: true,
            ..Default::default()
        };
        let q = bin_query(&state);
        assert_eq!(q, "kind:2 label:3 unused q:sunset kind: unused");
        let bin = SmartBin { name: "SFX".into(), query: q.clone() };
        state.search.clear();
        state.kind_filter = 0;
        state.label_filter = 0;
        state.unused_only = false;
        apply_bin(&mut state, &bin.query);
        assert_eq!(
            (state.search.as_str(), state.kind_filter, state.label_filter, state.unused_only),
            ("sunset kind: unused", 2, 3, true)
        );
        // an empty filter round-trips to an empty query, and applying it clears everything
        apply_bin(&mut state, "");
        assert!(!filter_active(&state));
        assert_eq!(bin_query(&state), "");
        // and the sidebar block: saving through the tree's inline field lands on the project (undo pushed once)
        let mut project = Project::new();
        project.add_asset(asset(0, ClipKind::Video, 5.0));
        let mut settings = Settings::default();
        let palette = Palette::new(true, egui::Color32::WHITE);
        let ctx = headless_ctx();
        let mut state = LibraryState { kind_filter: 1, new_bin: Some("Video only".into()), ..Default::default() };
        let mut pushes = 0;
        for steal in [false, false, true] {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                if steal {
                    ctx.memory_mut(|m| m.request_focus(egui::Id::new("elsewhere")));
                    // commits the field
                }
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut undo = |_: &Project| pushes += 1;
                    show(ui, &mut state, &mut project, &mut settings, None, &palette, false, &mut undo);
                });
            });
        }
        assert_eq!(project.smart_bins, vec![SmartBin { name: "Video only".into(), query: "kind:1".into() }]);
        assert_eq!(pushes, 1);
        assert!(state.new_bin.is_none());
    }

    /// The idle-CPU-0% gate: a populated, non-searching Library pane (offline badge, a subclip, a
    /// smart bin, both views) requests no repaint after it has settled.
    /// A scratch folder for the linked-bin tests (removed on drop).
    struct LinkTmp(std::path::PathBuf);
    impl LinkTmp {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("se-lib-linked-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            LinkTmp(p)
        }
        fn file(&self, rel: &str) {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"x").unwrap();
        }
    }
    impl Drop for LinkTmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Run frames until the linked listings have landed (the worker wakes the context; a test just waits).
    fn linked_frames(
        ctx: &egui::Context,
        state: &mut LibraryState,
        project: &mut Project,
        settings: &mut Settings,
    ) -> Vec<egui::epaint::ClippedShape> {
        let palette = Palette::new(true, egui::Color32::WHITE);
        let mut shapes = Vec::new();
        for _ in 0..200 {
            let out = ctx.run(tall(1200.0), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut undo = |_: &Project| {};
                    show(ui, state, project, settings, None, &palette, false, &mut undo);
                });
            });
            shapes = out.shapes;
            if text_rect(&shapes, "Listing…").is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        shapes
    }

    /// A linked bin starts closed and unread; opening it lists its sub-folders as nested bins and its
    /// files as rows (no assets), and a sub-bin opens the same way, one level at a time.
    #[test]
    fn expanding_a_linked_bin_lists_nested_bins_and_files() {
        let t = LinkTmp::new("expand");
        t.file("clip1.mp4");
        t.file("clip10.mp4");
        t.file("clip2.mp4");
        t.file("SFX/boom.wav");
        t.file("SFX/Impacts/crash.mp3");
        let mut project = Project::new();
        let bin = project.link_bin(&t.0.to_string_lossy(), Some("Assets"));
        let mut settings = Settings::default();
        let ctx = headless_ctx();
        let mut state = LibraryState::default();

        let shapes = linked_frames(&ctx, &mut state, &mut project, &mut settings);
        assert!(text_rect(&shapes, "Assets").is_some(), "the bin is drawn");
        assert!(text_rect(&shapes, "clip1.mp4").is_none(), "closed: nothing listed");
        assert!(state.linked.listed().is_empty(), "a closed linked bin is never read");

        state.flipped.push(format!("f:{bin}"));
        let shapes = linked_frames(&ctx, &mut state, &mut project, &mut settings);
        let y = |s: &str| text_rect(&shapes, s).unwrap_or_else(|| panic!("{s} not drawn")).top();
        assert!(y("SFX") < y("clip1.mp4"), "sub-bins first");
        assert!(y("clip2.mp4") < y("clip10.mp4"), "natural order");
        assert!(text_rect(&shapes, "boom.wav").is_none(), "the sub-bin is not read until it opens");
        assert!(project.assets.is_empty());

        state.flipped.push(format!("f:{bin}/SFX"));
        let shapes = linked_frames(&ctx, &mut state, &mut project, &mut settings);
        assert!(text_rect(&shapes, "boom.wav").is_some());
        assert!(text_rect(&shapes, "Impacts").is_some(), "the next level down is a bin too");
        assert!(project.assets.is_empty(), "listing never imports");

        // a file that has been used draws once, as its asset
        let used = t.0.join("clip2.mp4").to_string_lossy().into_owned();
        project.add_asset(crate::engine::import::placeholder(&used));
        let shapes = linked_frames(&ctx, &mut state, &mut project, &mut settings);
        let n = shapes
            .iter()
            .filter(|c| matches!(&c.shape, egui::epaint::Shape::Text(x) if x.galley.text() == "clip2.mp4"))
            .count();
        assert_eq!(n, 1, "an asset row, not an asset row plus a file row");
    }

    /// A file row in a linked bin drags as a file path - the same payload the timeline turns into ONE asset
    /// (`App::import_files` reuses a path already in the library).
    #[test]
    fn a_linked_file_drags_as_its_path() {
        let state = LibraryState::default();
        let p = r"C:\Assets\boom.wav".to_string();
        assert!(matches!(drag_payload(&state, Pick::Path(p.clone())), DragPayload::Path(x) if x == p));
    }

    /// A linked bin whose folder is gone shows offline (warning, no arrow) instead of an empty bin.
    #[test]
    fn a_missing_linked_folder_shows_offline() {
        let t = LinkTmp::new("offline");
        let gone = t.0.join("unplugged");
        let mut project = Project::new();
        let bin = project.link_bin(&gone.to_string_lossy(), Some("Drive"));
        let ok = project.link_bin(&t.0.to_string_lossy(), Some("Here"));
        let mut settings = Settings::default();
        let ctx = headless_ctx();
        let mut state = LibraryState::default();
        linked_frames(&ctx, &mut state, &mut project, &mut settings);
        state.linked.poll(); // what the watcher thread does every pass
        linked_frames(&ctx, &mut state, &mut project, &mut settings);
        let marked = |b: &str| ctx.data(|d| d.get_temp::<bool>(egui::Id::new(("lib_linked_offline", b)))).unwrap_or(false);
        assert!(marked(&bin), "the missing folder's bin is offline");
        assert!(!marked(&ok));
        assert!(project.relink_bin(&bin, &t.0.to_string_lossy()));
        state.linked.set_roots(project.linked_bins.iter().map(|b| b.path.as_str()));
        state.linked.poll();
        linked_frames(&ctx, &mut state, &mut project, &mut settings);
        assert!(!marked(&bin), "relinked: online again");
    }

    /// The idle-CPU-0% gate with an open linked bin: once its listing and the probes have landed, the
    /// pane draws nothing new and asks for no repaint.
    #[test]
    fn assert_no_idle_repaint_library_linked_bin() {
        let t = LinkTmp::new("idle");
        for i in 0..20 {
            t.file(&format!("clip{i}.mp4"));
        }
        t.file("Sub/a.wav");
        let mut project = Project::new();
        let bin = project.link_bin(&t.0.to_string_lossy(), None);
        let mut settings = Settings::default();
        let palette = Palette::new(true, egui::Color32::WHITE);
        let ctx = headless_ctx();
        let mut state = LibraryState { linked: crate::engine::linked_bins::Cache::new(&["mp4", "wav"], |_| Some(1.0)), ..Default::default() };
        state.flipped.push(format!("f:{bin}"));
        // let the listing and the duration probes land
        for _ in 0..100 {
            linked_frames(&ctx, &mut state, &mut project, &mut settings);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        for _ in 0..30 {
            let _ = ctx.run(tall(1200.0), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut undo = |_: &Project| panic!("no undo without edits");
                    show(ui, &mut state, &mut project, &mut settings, None, &palette, false, &mut undo);
                });
            });
        }
        assert!(!ctx.has_requested_repaint(), "an idle linked bin requested a repaint");
    }

    #[test]
    fn assert_no_idle_repaint_library_pane() {
        let mut project = Project::new();
        for i in 0..12 {
            let mut a = asset(0, ClipKind::Video, 5.0 + i as f64);
            a.path = format!(r"C:\media\idle{i}.mp4");
            let id = project.add_asset(a);
            if i == 3 {
                project.add_subclip(id, 1.0, 2.0, Some("take".into()));
            }
        }
        project.smart_bins.push(SmartBin { name: "Long".into(), query: "kind:1".into() });
        let mut settings = Settings::default();
        let palette = Palette::new(true, egui::Color32::WHITE);
        for view in [0, 1] {
            let ctx = headless_ctx();
            let mut state = LibraryState { view, selected: Some(project.assets[1].id), ..Default::default() };
            state.offline.insert(project.assets[0].id);
            for _ in 0..30 {
                let _ = ctx.run(tall(900.0), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let mut undo = |_: &Project| panic!("no undo without edits");
                        show(ui, &mut state, &mut project, &mut settings, None, &palette, false, &mut undo);
                    });
                });
            }
            assert!(!ctx.has_requested_repaint(), "view {view}: an idle library pane requested a repaint");
        }
    }

    /// The Media Browser lists the user's standard folders first, each one that exists, with no Unlink.
    #[test]
    fn media_browser_lists_known_folders() {
        let dirs = known_folders();
        assert!(dirs.iter().all(|(_, d)| std::path::Path::new(d).is_dir()), "{dirs:?}");
        if dirs.is_empty() {
            return; // a profile with none of them (CI) - nothing to draw
        }
        let mut project = Project::new();
        let mut settings = Settings::default();
        let mut state = LibraryState::media_browser();
        let mut pane = Pane::new(420.0, 900.0);
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        let first = dirs[0].0; // the standard name, even when the folder is redirected
        let (top, recent) =
            (text_rect(&shapes, first).expect("known folder drawn"), text_rect(&shapes, "Recent").unwrap());
        assert!(top.top() < recent.top(), "known folders sit above Recent");
        pane.step(&mut state, &mut project, &mut settings, press(top.center(), egui::PointerButton::Secondary));
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        assert!(text_rect(&shapes, crate::paths::per_os!("Reveal in Explorer", "Reveal in Finder")).is_some() && text_rect(&shapes, "Unlink folder").is_none());
    }

    /// A folder in the Media Browser imports as a bin: its menu hands the folder's path to the app, which
    /// routes it through the import funnel (`take_folders`).
    #[test]
    fn browser_folder_menu_imports_it_as_a_bin() {
        let dirs = known_folders();
        let Some((first, dir)) = dirs.first() else { return }; // a profile with none of them (CI)
        let (mut project, mut settings) = (Project::new(), Settings::default());
        let mut state = LibraryState::media_browser();
        let mut pane = Pane::new(420.0, 900.0);
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        let at = text_rect(&shapes, first).expect("known folder drawn").center();
        let r = menu_pick(&mut pane, &mut state, &mut project, &mut settings, at, "Import folder as bin");
        assert_eq!(r.open_paths, vec![PathBuf::from(dir)]);
        assert!(project.assets.is_empty(), "the pane only asks; the app imports");
    }

    /// The header's folder button next to + Import asks the app for the folder picker.
    #[test]
    fn header_folder_button_asks_for_the_folder_picker() {
        let (mut project, mut settings) = (Project::new(), Settings::default());
        let mut state = LibraryState::default();
        let mut pane = Pane::new(300.0, 600.0);
        pane.step(&mut state, &mut project, &mut settings, vec![]);
        let (_, r0) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        let at = r0.folder_button.expect("folder button drawn").center();
        let (_, r) = pane.step(&mut state, &mut project, &mut settings, press(at, egui::PointerButton::Primary));
        assert!(r.import_folder && !r.import);
    }

    /// Same gate for the Media Browser pane (`tab` 1): recent files, a linked folder, both views.
    #[test]
    fn assert_no_idle_repaint_media_browser() {
        let mut project = Project::new();
        let mut settings = Settings::default();
        settings.touch_recent(r"C:\media\idle.mp4");
        let palette = Palette::new(true, egui::Color32::WHITE);
        for view in [0, 1] {
            let ctx = headless_ctx();
            let mut state = LibraryState { tab: 1, view, ..Default::default() };
            for _ in 0..30 {
                let _ = ctx.run(tall(900.0), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let mut undo = |_: &Project| panic!("no undo without edits");
                        show(ui, &mut state, &mut project, &mut settings, None, &palette, false, &mut undo);
                    });
                });
            }
            assert!(!ctx.has_requested_repaint(), "view {view}: an idle media browser requested a repaint");
        }
    }

    /// A subclip sits under its parent in the list; an orphan (parent gone) stays at the top level.
    #[test]
    fn subclips_nest_under_their_parent() {
        let mut project = Project::new();
        let parent = project.add_asset(asset(0, ClipKind::Video, 8.0));
        let sub = project.add_subclip(parent, 1.0, 2.0, Some("best take".into())).unwrap();
        let mut orphan = asset(0, ClipKind::Video, 3.0);
        orphan.path = r"C:\media\orphan.mp4".into();
        orphan.parent = Some(9999);
        let orphan = project.add_asset(orphan);
        let mut settings = Settings::default();
        let palette = Palette::new(true, egui::Color32::WHITE);
        let ctx = headless_ctx();
        let mut state = LibraryState::default();
        let out = ctx.run(tall(900.0), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut undo = |_: &Project| {};
                show(ui, &mut state, &mut project, &mut settings, None, &palette, false, &mut undo);
            });
        });
        assert_eq!(state.visible, vec![parent, sub, orphan], "parent, then its subclip, then the orphan");
        let p = text_rect(&out.shapes, "file0.mp4").expect("parent row");
        let s = text_rect(&out.shapes, "best take").expect("the subclip shows its own name");
        assert!(s.left() > p.left() + 8.0, "the subclip is indented under its parent");
        assert!(s.top() > p.top());
    }

    // ---- ws:media-library review fix ----
    /// A subclip-of-a-subclip (grandchild) used to be skipped entirely: `Tree::assets` only nested one
    /// level, so a row deferred to its parent (itself deferred) was never drawn by anyone. It must now
    /// show up in `state.visible` (so keyboard nav reaches it) and sit indented one level deeper than
    /// its own parent.
    #[test]
    fn subclip_of_a_subclip_nests_under_its_parent() {
        let mut project = Project::new();
        let master = project.add_asset(asset(0, ClipKind::Video, 100.0));
        let child = project.add_subclip(master, 10.0, 20.0, Some("child".into())).unwrap();
        let grandchild = project.add_subclip(child, 2.0, 5.0, Some("grandchild".into())).unwrap();
        let mut settings = Settings::default();
        let palette = Palette::new(true, egui::Color32::WHITE);
        let ctx = headless_ctx();
        let mut state = LibraryState::default();
        let out = ctx.run(tall(900.0), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut undo = |_: &Project| {};
                show(ui, &mut state, &mut project, &mut settings, None, &palette, false, &mut undo);
            });
        });
        assert_eq!(state.visible, vec![master, child, grandchild], "grandchild must not be dropped");
        let m = text_rect(&out.shapes, "file0.mp4").expect("master row");
        let c = text_rect(&out.shapes, "child").expect("the child shows its own name");
        let g = text_rect(&out.shapes, "grandchild").expect("the grandchild shows its own name");
        assert!(c.left() > m.left() + 8.0, "the child is indented under the master");
        assert!(g.left() > c.left() + 8.0, "the grandchild is indented one level deeper than its parent");
        assert!(g.top() > c.top() && c.top() > m.top());
    }

    /// Regression: every asset row built its "Move to folder" list each frame, closed menu or not -
    /// O(assets) per row, O(assets^2) per frame: most of the UI frame on a 216-asset project.
    #[test]
    fn asset_rows_build_the_folder_list_only_when_the_menu_opens() {
        let src = include_str!("library.rs");
        let body = &src[src.find("fn asset_menu(").unwrap()..];
        let open = body.find("menu::context(").unwrap();
        assert!(!body[..open].contains("folder_tree_names("), "the list belongs inside the menu closure");
    }

    /// 1000 assets in the list stay cheap per frame (no per-row decode, no O(n²) walks) - same
    /// shape and budget philosophy as `timeline::tests::headless_1000_clips_stays_fast`.
    #[test]
    fn headless_1000_assets_stays_fast() {
        let mut project = Project::new();
        for i in 0..1000 {
            let mut a = asset(0, ClipKind::Video, 5.0);
            a.path = format!(r"C:\media\perf{i:04}.mp4");
            a.label = (i % 8) as u8 + 1;
            a.tags = vec!["t".into()];
            project.add_asset(a);
        }
        let mut settings = Settings::default();
        let palette = Palette::new(true, egui::Color32::WHITE);
        let ctx = headless_ctx();
        let mut state = LibraryState::default();
        let mut frame = |state: &mut LibraryState| {
            let _ = ctx.run(tall(900.0), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut undo = |_: &Project| {};
                    show(ui, state, &mut project, &mut settings, None, &palette, false, &mut undo);
                });
            });
        };
        frame(&mut state);
        // (the quickest of ten: the other tests share the processor, and what this looks for is in every frame)
        let ms = (0..10)
            .map(|_| {
                let t0 = std::time::Instant::now();
                frame(&mut state);
                t0.elapsed().as_secs_f64() * 1000.0
            })
            .fold(f64::MAX, f64::min);
        println!("library: 1000 assets, list view: {ms:.2} ms/frame");
        assert_eq!(state.visible.len(), 1000);
        // ponytail: every row is still laid out (no show_rows virtualisation, the tree is not
        // uniform); the budget catches per-row decodes / stat calls / quadratic walks, not layout
        assert!(ms < 40.0, "1000-asset frame took {ms:.2} ms");
    }

    // ---- ws:library-surface ----

    /// A headless Library pane: one `step` = one frame, 1 s after the last (so two separate clicks are
    /// never read as a double-click), returning that frame's shapes and response.
    struct Pane {
        ctx: egui::Context,
        size: egui::Vec2,
        t: f64,
        ytdlp: bool,
        undos: usize,
        palette: Palette,
        /// Held modifiers (on RawInput, where egui reads them for clicks).
        mods: egui::Modifiers,
    }

    impl Pane {
        fn new(w: f32, h: f32) -> Self {
            let palette = Palette::new(true, egui::Color32::WHITE);
            let mods = egui::Modifiers::NONE;
            Pane { ctx: headless_ctx(), size: egui::vec2(w, h), t: 0.0, ytdlp: false, undos: 0, palette, mods }
        }

        fn step(
            &mut self,
            state: &mut LibraryState,
            project: &mut Project,
            settings: &mut Settings,
            events: Vec<egui::Event>,
        ) -> (Vec<egui::epaint::ClippedShape>, LibraryResponse) {
            self.t += 1.0;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                time: Some(self.t),
                events,
                modifiers: self.mods,
                ..Default::default()
            };
            let (mut resp, mut undos) = (LibraryResponse::default(), 0);
            let (palette, ytdlp) = (&self.palette, self.ytdlp);
            let out = self.ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut undo = |_: &Project| undos += 1;
                    resp = show(ui, state, project, settings, None, palette, ytdlp, &mut undo);
                });
            });
            self.undos += undos;
            (out.shapes, resp)
        }
    }

    /// Move to `at`, then press + release `button` there.
    fn press(at: egui::Pos2, button: egui::PointerButton) -> Vec<egui::Event> {
        let b = |pressed| egui::Event::PointerButton { pos: at, button, pressed, modifiers: Default::default() };
        vec![egui::Event::PointerMoved(at), b(true), b(false)]
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }
    }

    /// Right-click `at`, then click the menu row `item`: the response of the frame that clicked it.
    fn menu_pick(
        pane: &mut Pane,
        state: &mut LibraryState,
        project: &mut Project,
        settings: &mut Settings,
        at: egui::Pos2,
        item: &str,
    ) -> LibraryResponse {
        // an idle frame first: hit-testing uses last frame's widget rects, and a menu closed last frame
        // still covers `at` in them (a real pointer never re-clicks within one frame of a close)
        pane.step(state, project, settings, vec![]);
        pane.step(state, project, settings, press(at, egui::PointerButton::Secondary));
        let (shapes, _) = pane.step(state, project, settings, vec![]);
        let row = text_rect(&shapes, item).unwrap_or_else(|| {
            let texts: Vec<String> = shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    egui::epaint::Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                })
                .collect();
            panic!("menu row {item:?} not drawn: {texts:?}")
        });
        pane.step(state, project, settings, press(row.center(), egui::PointerButton::Primary)).1
    }

    /// The header is ONE row, even at 320 px (300 px has room for it in a Mac's font but not in Segoe UI:
    /// then `a_narrow_header_covers_nothing`): search, Filter ▾, View ▾ and + Import side by side and
    /// inside the pane. New ▾, More ▾, Import URL…, the selection strip and the bottom preview are gone.
    #[test]
    fn header_is_one_row_that_fits_320px() {
        let mut project = Project::new();
        project.add_asset(asset(0, ClipKind::Video, 5.0));
        let mut settings = Settings::default();
        let mut state = LibraryState { selected: Some(project.assets[0].id), ..Default::default() };
        let mut pane = Pane::new(320.0, 600.0);
        pane.ytdlp = true;
        pane.step(&mut state, &mut project, &mut settings, vec![]);
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        let search = pane.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new("lib_search_rect"))).expect("search");
        for label in ["Filter ▾", "View ▾", "Import"] {
            let r = text_rect(&shapes, label).unwrap_or_else(|| panic!("{label} not drawn"));
            assert!((r.center().y - search.center().y).abs() < 6.0, "{label} is off the search row: {r:?} {search:?}");
            assert!(r.right() <= 320.0, "{label} runs past the pane edge: {r:?}");
        }
        assert!(search.width() > 60.0, "the search box keeps room to type: {search:?}");
        for gone in ["New", "More", "Import URL", "1 selected", "Click a file", "Select a file", "description"] {
            assert!(text_rect(&shapes, gone).is_none(), "{gone:?} is still on screen");
        }
        assert!(text_rect(&shapes, "Browse").is_none(), "the Browse view is its own pane now");
    }

    /// A narrow Library (the Plan page's, any page's in a small window) covers none of its header's controls: search,
    /// Filter, View and Import are apart from each other and inside the pane, with filters on too.
    #[test]
    fn a_narrow_header_covers_nothing() {
        let mut project = Project::new();
        project.add_asset(asset(0, ClipKind::Video, 5.0));
        let mut settings = Settings::default();
        for filters in [false, true] {
            for w in (190..460).step_by(5) {
                let mut state = LibraryState { kind_filter: filters as u8, unused_only: filters, ..Default::default() };
                let mut pane = Pane::new(w as f32, 600.0);
                pane.step(&mut state, &mut project, &mut settings, vec![]);
                let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
                let search = pane.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new("lib_search_rect"))).expect("search");
                let filter = if filters { "Filter (2) ▾" } else { "Filter ▾" };
                let mut at = vec![("search", search)];
                for label in [filter, "View ▾", "Import"] {
                    at.push((label, text_rect(&shapes, label).unwrap_or_else(|| panic!("{w} pt: {label} not drawn"))));
                }
                for (i, (a, ra)) in at.iter().enumerate() {
                    assert!(ra.left() >= 0.0 && ra.right() <= w as f32, "{w} pt: {a} runs past the pane: {ra:?}");
                    for (b, rb) in &at[i + 1..] {
                        assert!(!ra.intersects(*rb), "{w} pt: {a} {ra:?} is over {b} {rb:?}");
                    }
                }
                assert!(search.width() >= 60.0, "{w} pt: the box shows its own hint: {search:?}");
            }
        }
    }

    /// The empty Library's prompt and both its buttons are whole in a narrow pane too.
    #[test]
    fn an_empty_narrow_library_shows_both_buttons() {
        let (mut project, mut settings) = (Project::new(), Settings::default());
        for w in (190..460).step_by(5) {
            let (mut state, mut pane) = (LibraryState::default(), Pane::new(w as f32, 600.0));
            pane.step(&mut state, &mut project, &mut settings, vec![]);
            let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
            let at = ["Import media…", "Import folder…", "Drop video, audio or images here"].map(|t| (t, text_rect(&shapes, t).unwrap_or_else(|| panic!("{w} pt: {t}"))));
            for (i, (t, r)) in at.iter().enumerate() {
                assert!(r.left() > 8.0 && r.right() < w as f32 - 8.0, "{w} pt: {t} is cut: {r:?}");
                assert!(at[i + 1..].iter().all(|(_, o)| !o.intersects(*r)), "{w} pt: {t} is under another: {at:?}");
            }
        }
    }

    /// Right-click on bare space is the pane-level menu: every verb the header lost lives there.
    #[test]
    fn empty_area_menu_has_the_pane_verbs() {
        let mut project = Project::new();
        project.add_asset(asset(0, ClipKind::Video, 5.0)); // on no timeline: unused
        let mut settings = Settings::default();
        let mut state = LibraryState::default();
        let mut pane = Pane::new(420.0, 900.0);
        pane.ytdlp = true;
        pane.step(&mut state, &mut project, &mut settings, vec![]);
        let bare = egui::pos2(200.0, 800.0);
        pane.step(&mut state, &mut project, &mut settings, press(bare, egui::PointerButton::Secondary));
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        for item in [
            "Import Media…",
            "Import Folder as Bin…",
            "Import from URL…",
            "New folder",
            "New sequence",
            "Add Adjustment Layer",
            "Sort",
            "Columns",
            "Link folder…",
            "Consolidate Media…",
            "Remove unused (1)",
            "Open Project…",
        ] {
            assert!(text_rect(&shapes, item).is_some(), "{item:?} missing from the empty-area menu");
        }
        // one click on New sequence makes one, in one undo step
        let at = text_rect(&shapes, "New sequence").unwrap().center();
        let (_, r) = pane.step(&mut state, &mut project, &mut settings, press(at, egui::PointerButton::Primary));
        assert_eq!((project.sequences.len(), pane.undos), (1, 1));
        assert!(r.edited);
        // Remove unused is instant (no confirm): the count comes back for the app's Undo toast
        let r = menu_pick(&mut pane, &mut state, &mut project, &mut settings, bare, "Remove unused (1)");
        assert_eq!(r.removed_unused, Some(1));
        assert!(project.assets.is_empty());
        // an Action row queues its Action for App::update, exactly like the menu bar's row
        let _ = menu::take_queued();
        menu_pick(&mut pane, &mut state, &mut project, &mut settings, bare, "Import Media…");
        assert_eq!(menu::take_queued(), vec![Action::ImportMedia]);
        menu_pick(&mut pane, &mut state, &mut project, &mut settings, bare, "Import Folder as Bin…");
        assert_eq!(menu::take_queued(), vec![Action::ImportFolder]);
        // no yt-dlp: no URL import; nothing unused: no Remove unused
        pane.ytdlp = false;
        pane.step(&mut state, &mut project, &mut settings, press(bare, egui::PointerButton::Secondary));
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        assert!(text_rect(&shapes, "Import from URL…").is_none());
        assert!(text_rect(&shapes, "Remove unused").is_none(), "hidden at 0");
        pane.step(&mut state, &mut project, &mut settings, vec![key(egui::Key::Escape)]);
        // Browse: the disk verbs, not the project's
        state.tab = 1;
        settings.touch_recent(r"C:\media\old.mp4");
        pane.step(&mut state, &mut project, &mut settings, press(bare, egui::PointerButton::Secondary));
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        assert!(text_rect(&shapes, "Clear recent").is_some() && text_rect(&shapes, "Link folder…").is_some());
        assert!(text_rect(&shapes, "New sequence").is_none(), "project verbs stay in Project");
    }

    /// An asset's right-click acts on the whole selection it is part of: Remove takes both, Convert…
    /// takes the quick path for both, Compress… opens on the clicked one; Open in Source names it.
    #[test]
    fn item_menu_acts_on_the_selection() {
        let mut project = Project::new();
        let a = project.add_asset(asset(0, ClipKind::Video, 5.0));
        let mut second = asset(0, ClipKind::Video, 5.0);
        second.path = r"C:\media\two.mp4".into();
        let b = project.add_asset(second);
        let mut settings = Settings::default();
        let mut state =
            LibraryState { sel_ids: vec![a, b], selected: Some(a), seen_selected: Some(a), ..Default::default() };
        let mut pane = Pane::new(420.0, 900.0);
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        let at = text_rect(&shapes, "file0.mp4").expect("row a").center();
        let r = menu_pick(&mut pane, &mut state, &mut project, &mut settings, at, "Convert…");
        let t = crate::engine::convert::TARGETS[0].to_string();
        assert_eq!(r.convert, vec![(a, t.clone()), (b, t)], "every selected id, default target");
        assert_eq!(r.convert_dialog, None, "no single-file window for a multi-selection");
        let r = menu_pick(&mut pane, &mut state, &mut project, &mut settings, at, "Compress…");
        assert_eq!(r.compress, Some(a), "Compress… stays single-target");
        let r = menu_pick(&mut pane, &mut state, &mut project, &mut settings, at, "Open in Source");
        assert_eq!(r.source, Some((PathBuf::from(r"C:\media\file0.mp4"), Some(a), false)));
        let r = menu_pick(&mut pane, &mut state, &mut project, &mut settings, at, "Remove from project");
        assert_eq!(r.remove, vec![a, b], "Remove takes the whole selection");
        // a single selection's Convert… opens the options window
        state.sel_ids = vec![a];
        let r = menu_pick(&mut pane, &mut state, &mut project, &mut settings, at, "Convert…");
        assert_eq!((r.convert_dialog, r.convert.len()), (Some(a), 0));
    }

    /// ws:audio-visualizer: an audio file's menu offers Add with Audio Visualizer and reports that file;
    /// a video's menu does not offer it.
    #[test]
    fn an_audio_file_offers_add_with_audio_visualizer() {
        let mut project = Project::new();
        let mut song = asset(0, ClipKind::Audio, 30.0);
        song.path = r"C:\media\song.mp3".into();
        let song = project.add_asset(song);
        let mut clip = asset(0, ClipKind::Video, 5.0);
        clip.path = r"C:\media\shot.mp4".into();
        project.add_asset(clip);
        let mut settings = Settings::default();
        let mut state = LibraryState::default();
        let mut pane = Pane::new(420.0, 900.0);
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        let at = |n: &str| text_rect(&shapes, n).expect("row").center();
        let r = menu_pick(&mut pane, &mut state, &mut project, &mut settings, at("song.mp3"), "Add with Audio Visualizer");
        assert_eq!(r.add_with_visualizer, vec![song]);
        pane.step(&mut state, &mut project, &mut settings, vec![]);
        pane.step(&mut state, &mut project, &mut settings, press(at("shot.mp4"), egui::PointerButton::Secondary));
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        assert!(text_rect(&shapes, "Add to timeline at playhead").is_some(), "the menu is open");
        assert!(text_rect(&shapes, "Add with Audio Visualizer").is_none(), "not for a video");
    }

    /// A click only selects; a double-click opens Source; Ctrl / Shift build an ordered selection;
    /// Ctrl+A takes every row; the bulk menu's Add follows the CLICK order, not the display order;
    /// a multi-selection drags as one ordered payload. Folders are full-width rows in the same selection.
    #[test]
    fn clicks_select_and_bulk_add_keeps_the_click_order() {
        let mut project = Project::new();
        project.add_folder("Bin");
        let ids: Vec<Id> = (0..3)
            .map(|i| {
                let mut a = asset(0, ClipKind::Video, 5.0);
                a.path = format!(r"C:\media\clip{i}.mp4");
                project.add_asset(a)
            })
            .collect();
        let mut settings = Settings::default();
        let mut state = LibraryState::default();
        let mut pane = Pane::new(420.0, 900.0);
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        let at = |n: usize| text_rect(&shapes, &format!("clip{n}.mp4")).expect("row").center();
        let primary = egui::PointerButton::Primary;
        // plain click: selected, Source untouched
        let (_, r) = pane.step(&mut state, &mut project, &mut settings, press(at(2), primary));
        assert_eq!((state.sel_ids.clone(), r.source), (vec![ids[2]], None), "a click only selects");
        // double-click: Source
        let mut ev = press(at(1), primary);
        ev.extend(press(at(1), primary));
        let (_, r) = pane.step(&mut state, &mut project, &mut settings, ev);
        assert_eq!(r.source.map(|s| s.1), Some(Some(ids[1])), "a double-click opens Source");
        // click 2, Ctrl+click 0: the click order, not the display order
        pane.step(&mut state, &mut project, &mut settings, press(at(2), primary));
        let ctrl = egui::Modifiers::COMMAND;
        pane.mods = ctrl;
        pane.step(&mut state, &mut project, &mut settings, press(at(0), primary));
        pane.mods = egui::Modifiers::NONE;
        assert_eq!(state.sel_ids, vec![ids[2], ids[0]], "ctrl adds in click order");
        let r = menu_pick(&mut pane, &mut state, &mut project, &mut settings, at(0), "Add to timeline at playhead");
        assert_eq!((r.add_to_timeline, r.place), (vec![ids[2], ids[0]], PlaceAt::Playhead), "selection order");
        let r = menu_pick(&mut pane, &mut state, &mut project, &mut settings, at(2), "Insert at playhead");
        assert_eq!((r.add_to_timeline.len(), r.place), (2, PlaceAt::Insert));
        let r = menu_pick(&mut pane, &mut state, &mut project, &mut settings, at(0), "New sequence from selection");
        assert!(r.new_sequence && r.add_to_timeline == vec![ids[2], ids[0]]);
        // dragging one of them carries the whole selection, in order
        let p = drag_payload(&state, Pick::Asset(ids[0]));
        assert!(matches!(p, DragPayload::Assets(ref v) if *v == vec![ids[2], ids[0]]), "{p:?}");
        // right-clicking an unselected row selects just it (an idle frame first, as in `menu_pick`)
        pane.step(&mut state, &mut project, &mut settings, vec![]);
        pane.step(&mut state, &mut project, &mut settings, press(at(1), egui::PointerButton::Secondary));
        assert_eq!(state.sel_ids, vec![ids[1]]);
        pane.step(&mut state, &mut project, &mut settings, vec![key(egui::Key::Escape)]);
        pane.step(&mut state, &mut project, &mut settings, vec![]);
        // Shift range from the anchor (1) down to 2
        pane.mods = egui::Modifiers::SHIFT;
        pane.step(&mut state, &mut project, &mut settings, press(at(2), primary));
        pane.mods = egui::Modifiers::NONE;
        assert_eq!(state.sel_ids, vec![ids[1], ids[2]]);
        // Ctrl+A: every row, the folder too
        let ctrl_a =
            egui::Event::Key { key: egui::Key::A, physical_key: None, pressed: true, repeat: false, modifiers: ctrl };
        let _ = pane.ctx.run(egui::RawInput { events: vec![ctrl_a], modifiers: ctrl, ..Default::default() }, |ctx| {
            keyboard(&mut state, ctx);
        });
        assert_eq!((state.sel_ids.len(), state.sel_folders.clone()), (3, vec!["Bin".to_string()]));
        // the folder is a full-width row: a click at its far right selects it (and only it)
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        let bin = text_rect(&shapes, "Bin").expect("folder row");
        pane.step(&mut state, &mut project, &mut settings, press(egui::pos2(380.0, bin.center().y), primary));
        assert_eq!(state.sel_folders, vec!["Bin".to_string()], "the far right of a folder row selects it");
        assert!(state.sel_ids.is_empty());
    }

    /// Info… is the one place description and tags are edited now that the bottom preview is gone:
    /// nothing until it is asked for, one undo per visit to a field, and it closes with its asset.
    #[test]
    fn info_window_edits_description_and_tags() {
        let mut project = Project::new();
        let id = project.add_asset(asset(0, ClipKind::Video, 5.0));
        let mut settings = Settings::default();
        let mut state = LibraryState::default();
        let mut pane = Pane::new(700.0, 900.0);
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        assert!(text_rect(&shapes, "tags, comma, separated").is_none(), "no editor until Info… is asked for");
        let at = text_rect(&shapes, "file0.mp4").expect("row").center();
        menu_pick(&mut pane, &mut state, &mut project, &mut settings, at, "Info…");
        assert_eq!(state.info, Some(Pick::Asset(id)));
        pane.step(&mut state, &mut project, &mut settings, vec![]);
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        assert!(text_rect(&shapes, "description").is_some());
        let tags = text_rect(&shapes, "tags, comma, separated").expect("tags field").center();
        pane.step(&mut state, &mut project, &mut settings, press(tags, egui::PointerButton::Primary));
        pane.step(&mut state, &mut project, &mut settings, vec![egui::Event::Text("drone, dusk".into())]);
        pane.step(&mut state, &mut project, &mut settings, vec![]);
        assert_eq!(project.asset(id).unwrap().tags, vec!["drone".to_string(), "dusk".to_string()]);
        assert_eq!(pane.undos, 1, "one undo per visit to the field, not per keystroke");
        project.assets.clear(); // removed (or undone away): the window goes with it
        pane.step(&mut state, &mut project, &mut settings, vec![]);
        assert_eq!(state.info, None);
    }

    /// Sequences are rows: drag one to nest it on the timeline (`DragPayload::Sequence` was never built
    /// before), double-click to open it, and rename / delete it from its right-click.
    #[test]
    fn sequence_rows_drag_open_rename_and_delete() {
        let mut project = Project::new();
        let seq = project.new_sequence("Intro", 1280, 720, 30.0);
        let mut settings = Settings::default();
        let mut state = LibraryState::default();
        let mut pane = Pane::new(420.0, 900.0);
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        let at = text_rect(&shapes, "Intro").expect("the sequence has a row").center();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let to = at + egui::vec2(60.0, 0.0);
        pane.step(&mut state, &mut project, &mut settings, vec![egui::Event::PointerMoved(at), button(at, true)]);
        pane.step(&mut state, &mut project, &mut settings, vec![egui::Event::PointerMoved(at + egui::vec2(30.0, 0.0))]);
        pane.step(&mut state, &mut project, &mut settings, vec![egui::Event::PointerMoved(to)]);
        let payload = egui::DragAndDrop::payload::<DragPayload>(&pane.ctx);
        assert!(matches!(payload.as_deref(), Some(DragPayload::Sequence(s)) if *s == seq), "{payload:?}");
        pane.step(&mut state, &mut project, &mut settings, vec![button(to, false)]);
        // one click selects it without opening it
        pane.t += 1.0;
        let (_, r) = pane.step(&mut state, &mut project, &mut settings, press(at, egui::PointerButton::Primary));
        assert_eq!((state.sel_seq, r.open_sequence), (Some(seq), None));
        pane.t += 1.0;
        // double-click opens it
        let dbl = [press(at, egui::PointerButton::Primary), press(at, egui::PointerButton::Primary)].concat();
        let (_, r) = pane.step(&mut state, &mut project, &mut settings, dbl);
        assert_eq!(r.open_sequence, Some(seq));
        // Rename: an inline field that commits on Enter, in one undo step
        let before = pane.undos;
        menu_pick(&mut pane, &mut state, &mut project, &mut settings, at, "Rename");
        state.rename_seq.as_mut().expect("renaming").1 = "Opening".into();
        pane.step(&mut state, &mut project, &mut settings, vec![]);
        pane.step(&mut state, &mut project, &mut settings, vec![key(egui::Key::Enter)]);
        pane.step(&mut state, &mut project, &mut settings, vec![]);
        assert_eq!(project.sequences[0].name, "Opening");
        assert!(state.rename_seq.is_none());
        assert_eq!(pane.undos, before + 1);
        // Delete: gone, and the name comes back for the Undo toast
        let r = menu_pick(&mut pane, &mut state, &mut project, &mut settings, at, "Delete");
        assert!(project.sequences.is_empty());
        assert_eq!(r.deleted_sequence.as_deref(), Some("Opening"));
    }

    /// Any asset (not just a subclip) renames from its right-click; the file keeps its name.
    #[test]
    fn plain_asset_renames_from_menu() {
        let mut project = Project::new();
        let id = project.add_asset(asset(0, ClipKind::Video, 5.0));
        let mut settings = Settings::default();
        let mut state = LibraryState::default();
        let mut pane = Pane::new(420.0, 900.0);
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        let at = text_rect(&shapes, "file0.mp4").expect("row").center();
        menu_pick(&mut pane, &mut state, &mut project, &mut settings, at, "Rename");
        pane.step(&mut state, &mut project, &mut settings, vec![]);
        state.rename_asset.as_mut().expect("renaming").1 = "Opening shot".into();
        pane.step(&mut state, &mut project, &mut settings, vec![]);
        pane.step(&mut state, &mut project, &mut settings, vec![key(egui::Key::Enter)]);
        pane.step(&mut state, &mut project, &mut settings, vec![]);
        assert_eq!(project.asset_names.get(&id).map(String::as_str), Some("Opening shot"));
        assert_eq!(project.asset(id).unwrap().name(), "file0.mp4");
    }

    /// The column header's right-click is its Columns menu.
    #[test]
    fn column_header_right_click_toggles_columns() {
        let mut project = Project::new();
        project.add_asset(asset(0, ClipKind::Video, 5.0));
        let mut settings = Settings::default();
        let mut state = LibraryState::default();
        let mut pane = Pane::new(420.0, 900.0);
        let (shapes, _) = pane.step(&mut state, &mut project, &mut settings, vec![]);
        let at = text_rect(&shapes, "Name").expect("column header").center();
        let r = menu_pick(&mut pane, &mut state, &mut project, &mut settings, at, "Fps");
        assert!(settings.library_columns.iter().any(|c| c == "fps"));
        assert!(r.settings_changed);
    }

    /// The idle-CPU-0% gate for the Info… window.
    #[test]
    fn assert_no_idle_repaint_library_info() {
        let mut project = Project::new();
        let id = project.add_asset(asset(0, ClipKind::Video, 5.0));
        let mut settings = Settings::default();
        let mut state = LibraryState { info: Some(Pick::Asset(id)), ..Default::default() };
        let mut pane = Pane::new(700.0, 900.0);
        for _ in 0..30 {
            pane.step(&mut state, &mut project, &mut settings, vec![]);
        }
        assert!(!pane.ctx.has_requested_repaint(), "an idle Info window requested a repaint");
    }

    // ---- fix/library-filter ----
    /// Draw the Library (twice, so the second frame sees the first's layout) with `input` on the last
    /// frame; the shapes of that frame.
    fn lib_frames(
        ctx: &egui::Context,
        state: &mut LibraryState,
        project: &mut Project,
        input: egui::RawInput,
    ) -> Vec<egui::epaint::ClippedShape> {
        let mut settings = Settings::default();
        let palette = Palette::new(true, egui::Color32::WHITE);
        let mut shapes = Vec::new();
        for raw in [tall(1200.0), input, tall(1200.0)] {
            let out = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let mut undo = |_: &Project| {};
                    show(ui, state, project, &mut settings, None, &palette, false, &mut undo);
                });
            });
            shapes = out.shapes;
        }
        shapes
    }

    fn filter_project() -> Project {
        let mut p = Project::new();
        for (name, kind, folder) in [
            ("whoosh.mp3", ClipKind::Audio, "Sounds/Whoosh"),
            ("day1.mp4", ClipKind::Video, "Footage/Day"),
            ("boom.mp3", ClipKind::Audio, ""),
        ] {
            let mut a = asset(0, kind, 3.0);
            a.path = format!(r"C:\media\{name}");
            a.folder = folder.into();
            p.add_asset(a);
        }
        p
    }

    /// The chip row is there exactly while a filter is on.
    #[test]
    fn chip_shows_when_a_filter_is_active() {
        let chips = |mut state: LibraryState| {
            let mut project = filter_project();
            let ctx = headless_ctx();
            lib_frames(&ctx, &mut state, &mut project, tall(1200.0));
            ctx.data(|d| d.get_temp::<bool>(egui::Id::new("lib_filter_chips"))).unwrap_or(false)
        };
        assert!(!chips(LibraryState::default()), "no filter, no chips");
        assert!(chips(LibraryState { kind_filter: 2, ..Default::default() }));
        assert!(chips(LibraryState { unused_only: true, ..Default::default() }));
        assert!(chips(LibraryState { search: "boom".into(), ..Default::default() }));
    }

    /// A chip's ✕ drops that one filter and leaves the others; "Clear filter" drops them all.
    #[test]
    fn a_chip_clears_its_filter_and_clear_filter_clears_all() {
        let mut project = filter_project();
        let ctx = headless_ctx();
        let mut state = LibraryState { kind_filter: 2, unused_only: true, search: "oo".into(), ..Default::default() };
        let shapes = lib_frames(&ctx, &mut state, &mut project, tall(1200.0));
        let at = text_rect(&shapes, "Audio  ✕").expect("the kind chip").center();
        let mut input = tall(1200.0);
        click_at(&mut input, at);
        let shapes = lib_frames(&ctx, &mut state, &mut project, input);
        assert_eq!(state.kind_filter, 0, "the Audio chip cleared the kind");
        assert!(state.unused_only && state.search == "oo", "the other filters stay");
        let at = text_rect(&shapes, "Clear filter").expect("the Clear filter button").center();
        let mut input = tall(1200.0);
        click_at(&mut input, at);
        lib_frames(&ctx, &mut state, &mut project, input);
        assert!(!filter_active(&state), "everything cleared");
    }

    /// The disclosure arrow of the row whose name is `name`, from the row's layout (indent, arrow, art).
    fn arrow_of(ctx: &egui::Context, shapes: &[egui::epaint::ClippedShape], name: &str) -> egui::Pos2 {
        let t = text_rect(shapes, name).unwrap_or_else(|| panic!("{name} not drawn"));
        let sp = ctx.style().spacing.item_spacing.x;
        egui::pos2(t.left() - sp - ROW_H * 16.0 / 9.0 - sp - ARROW / 2.0, t.center().y)
    }

    /// `time`: a click soon after another one is a double-click (which toggles once more) - space them out.
    fn shift_click(at: egui::Pos2, time: Option<f64>) -> egui::RawInput {
        let mut input = tall(1200.0);
        input.time = time;
        input.modifiers = egui::Modifiers::SHIFT; // modifiers ride on RawInput, not on the events
        input.events.push(egui::Event::PointerMoved(at));
        for pressed in [true, false] {
            input.events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::SHIFT,
            });
        }
        input
    }

    /// Shift+click on a bin's arrow closes it and every bin below it; again opens them all.
    #[test]
    fn shift_click_collapses_and_expands_everything_below() {
        let mut project = Project::new();
        for f in ["Alpha", "Alpha/Beta", "Alpha/Beta/Gamma", "Other"] {
            project.add_folder(f);
        }
        let ctx = headless_ctx();
        let mut state = LibraryState::default();
        let shapes = lib_frames(&ctx, &mut state, &mut project, tall(1200.0));
        assert!(text_rect(&shapes, "Gamma").is_some(), "project bins start open");
        let at = arrow_of(&ctx, &shapes, "Alpha");
        let shapes = lib_frames(&ctx, &mut state, &mut project, shift_click(at, None));
        assert!(text_rect(&shapes, "Beta").is_none(), "Alpha closed");
        for k in ["f:Alpha", "f:Alpha/Beta", "f:Alpha/Beta/Gamma"] {
            assert!(state.flipped.iter().any(|f| f == k), "{k} closed too: {:?}", state.flipped);
        }
        assert!(!state.flipped.iter().any(|f| f == "f:Other"), "a sibling is left alone");
        let shapes = lib_frames(&ctx, &mut state, &mut project, shift_click(at, Some(100.0)));
        assert!(text_rect(&shapes, "Gamma").is_some(), "Shift+click opened every level again");
        assert!(state.flipped.is_empty(), "back to the defaults: {:?}", state.flipped);
    }

    /// On a linked bin, Shift+click keeps opening sub-bins as their folders are listed, level by level.
    #[test]
    fn shift_click_expands_a_linked_bin_as_it_is_listed() {
        let t = LinkTmp::new("shift");
        t.file("Sub/Deeper/clip.mp4");
        let mut project = Project::new();
        project.link_bin(&t.0.to_string_lossy(), Some("Linked"));
        let ctx = headless_ctx();
        let mut settings = Settings::default();
        let mut state = LibraryState::default();
        let shapes = linked_frames(&ctx, &mut state, &mut project, &mut settings);
        let at = arrow_of(&ctx, &shapes, "Linked");
        lib_frames(&ctx, &mut state, &mut project, shift_click(at, None));
        let mut shapes = Vec::new();
        for _ in 0..50 {
            shapes = linked_frames(&ctx, &mut state, &mut project, &mut settings);
            if text_rect(&shapes, "clip.mp4").is_some() {
                break;
            }
        }
        assert!(text_rect(&shapes, "Deeper").is_some(), "the nested bin opened");
        assert!(text_rect(&shapes, "clip.mp4").is_some(), "down to the files, read as they opened");
        assert_eq!(state.expand_under.as_deref(), Some("f:Linked"));
    }
}

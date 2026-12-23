
# Hover-only controls and visible state

Source: branch feat/mac-port. Checked by reading the code and by renders of Edit, Media, Color,
Audio, Export and Home (1600x900 pt, also shrunk to 1280 px): `hover-state-*.png` beside this file. The selected-clip and
Tab-focus pictures are crops of the keyboard-undo agent's renders. The player and an actual finished / failed export were
read in source, not rendered.

Sweep: `.hovered()` / `contains_pointer` / `rect_contains_pointer` in src/ui and src/player. Nearly all of it is only a
highlight, a cursor shape or a wheel / key scope. **Controls really drawn only under the pointer: three** (track Solo,
the timeline tab's x, the auto-hiding player / full-screen bar). The bigger problem is state that a still picture does not show.

## Blockers

| id | file:line | what a screenshot shows | why it blocks | smallest additive fix |
|---|---|---|---|---|
| HS-01 | `src/ui/app/render_pane.rs:28`; `src/ui/app/files.rs:532-591`; `src/ui/jobs_ui.rs:128` (60 s log), `:133` + `:218` ("Recent" off by default); `src/ui/app/feedback.rs:209` | While exporting: file, bar, ETA, Cancel (good). Afterwards the Rendering pane says "No export running" whether it worked, failed or was cancelled; the top bar shows the same tick. The only result is a toast (10 s, error 12 s). A Jobs result exists for 60 s but only with "Recent" ticked. | An agent polling a long export misses the toast, then cannot tell done from failed. (The palette has "Play Last Export" and "Retry Export in Software", but nothing points there.) | Keep the last outcome and draw it in `render_pane::body` when idle: file name, "Done" / "Failed" / "Cancelled", the sentence, and the toast's own buttons (Play, Open Folder, Retry in Software...). `ExportFix.last_done` / `last_error` / `failed` already exist (`export_fix.rs:30,48-49,80`); buttons push existing Actions (`PlayLastExport`, `ExportRetrySoftware`, `ExportFindProblem`) and `contextmenu::reveal`. Store the outcome per export: today `last_error` is not cleared on success, nor `last_done` on failure. Also default `show_done` on. |
| HS-02 | `src/theme.rs:268` (`inactive.bg_fill = p.header`), `:285` (dark stroke) | An unticked checkbox is a small dot almost the colour of the panel: measured (28,33,40) on (22,27,34), contrast **1.07:1**. Seen on Max length, Target size, Jobs "Recent", Inspector Reverse and Keep pitch. Unfilled slider rails use the same colour. With rounding 8 it is a circle, so it also reads as a radio. | "Off" looks like "no control here". In property rows the label is a separate widget, so the dot is the only target. | In `visuals()`, give `widgets.inactive.bg_fill` a visible tone (`lighten(p.header, 0.25)`), leaving `weak_bg_fill` (buttons) alone: egui's checkbox, radio and slider rail read `bg_fill`. Four app uses to glance at: `html_ui.rs:318`, `screens.rs:175`, `settings_ui/hotkeys.rs:315,339`. |

## Slow

| id | file:line | what a screenshot shows | why it slows Skydive | smallest additive fix |
|---|---|---|---|---|
| HS-03 | `src/ui/app/mod.rs:1428` + `:1869`; `src/ui/app/menus.rs:147` | No project name and no unsaved mark. `App::title()` builds "*name - Simple Editor" but it goes only to the OS title, and the window draws its own bar. | Cannot tell which project is open or whether Save took, once the "Project saved" toast (10 s) is gone. | In `menu_bar`, paint file name + a dot while `self.dirty` in the free space between Help and the page tabs (or left of the Jobs indicator), as `titlebar::window` paints its title. Truncate; hide if there is no room. Tooltip: path, "Unsaved changes". |
| HS-04 | `src/ui/timeline/mod.rs:1248` | The selected clip has a 2 pt accent outline inside the clip. Accent on the video clip's blue is **1.27:1**; at 1280 px "Intro" (selected) and "Middle" look alike. | Selection decides what Delete, Split and the Inspector act on. Work-around: read the Inspector header (name, track, start, length). | When `selected`, also stroke 1 pt `pal.text` just inside the accent (same `rect_stroke`, `rect.shrink(2.0)`). Do it at `:987` too (tiny clips). |
| HS-05 | `src/ui/timeline/mod.rs:965`; `src/ui/timeline/paint.rs:506` | A disabled clip and a clip on a hidden / muted track both just get a 50 % darker body; the filmstrip is still painted at full brightness, so only a thin name strip changes. | A clip that is off looks on; "off" cannot be told from "its track is hidden". | Tint the filmstrip with `gamma_multiply(0.4)` when dimmed, and for `!clip.enabled` draw `Glyph::EyeOff` before the name, the way the Sequence / Container badge is drawn (`:1058`). |
| HS-06 | `src/ui/timeline/header.rs:60` | Track **Solo** ("S") is drawn only while the pointer is on the header, or while on. It has a right-click row (`:150`). | Not in any still picture; the name also shifts width on hover. | `show_solo = true` when the header is wide enough (`hr.width()` over ~110 pt), else as today. |
| HS-07 | `src/ui/layout.rs:1683` | With 2+ timelines the **x** on a timeline tab is drawn only on hover. Room for it is always reserved, and the hit area is live while invisible: a click at the right of a tab closes it. | Hidden control and a trap: clicking the blank end of a tab closes the sequence tab. Right-click > Close exists. | Drop `&& hovered`; draw the x at `gamma_multiply(0.6)` at rest, exactly as the "+" beside it is (`:1696`). |
| HS-08 | `src/ui/timeline/header.rs:158-165` | Ripple (Sync) and Magnetic have no mark on the track; only the right-click menu's ticks show them. Lock, hide and mute do show. | These change what a trim or Delete does to other clips. | When on, append a small "R" / "M" letter chip with `Cap::Text` (as Solo) in the header, tooltip with the full name; click toggles through the existing `track_toggle`. |
| HS-09 | `src/ui/autohide.rs:110` (`want`); `src/player/chrome.rs:416-435`; `src/ui/preview.rs:500-510` | Player and full-screen Preview: every control is gone 2.5 s after the mouse rests while playing, and at once when the pointer is outside, **even paused**. A key press (`poke`, `player/mod.rs:1076`) does not bring them back while the pointer is outside. A first click on the picture may only hide the bar instead of pausing. | A screenshot after moving the mouse often comes later than 2.5 s: a bare picture, no time, no buttons. Keyboard (Space, arrows, M, F) and the full right-click menu do work. | A tick row "Keep Controls Visible" in the player's right-click / More menu, stored as `prefs.autoplay` is, ORed into `hold` (`chrome.rs:423`); the same flag from Settings into `preview.rs:507`. Default off, so nothing changes for people. |
| HS-10 | `src/ui/tools.rs:1371` (`icon_button`), `src/player/chrome.rs:119`, `src/ui/titlebar.rs:79`, `src/ui/timeline/paint.rs:58` | After Tab, no focus mark on any hand-painted button (render: after 3 Tabs nothing on screen shows focus). egui's own buttons and fields do show it. | Keyboard use is blind: Enter / Space would press something unknown. | In those four helpers, `if r.has_focus()` stroke the rect 1.5 pt in the accent. Four edits cover the title bar, tool rail, timeline toolbar, track headers, transport and player. |
| HS-11 | `src/ui/layout.rs:1477`; users: `src/ui/app/mod.rs:1984`, `:1989`, `src/ui/app/layout_ctl.rs:64,74`, `src/ui/app/animator_ctl.rs:55`; `src/ui/curves.rs:1273,1289`; `src/ui/beat_aligner.rs:677` | Nothing shows which pane gets the keys. Several keys go by **where the pointer rests**: Delete / Ctrl+C / Ctrl+V over the curve graph edit keys, elsewhere they act on clips; Backspace is dropped over Curves / Nodes / Subtitles; Maximize and Stay on This Tab take the pane under the pointer. | Select a key, move the mouse away, press Delete: a clip goes instead. | Show it: in `pane_ui`, after the draw, stroke `ui.max_rect()` 1 pt accent (about 50 %) when it is the hovered pane. The Source monitor already outlines itself this way when Space goes to it (`source_ui.rs:469`). Mouse way for the two pane actions exists on the tab's right-click. |
| HS-12 | `src/ui/menu.rs:214`; `src/ui/app/actions.rs:46-89` | "Undo" and "Redo" say nothing about what they would undo, and running one gives no message. Names exist only in the History panel (Window > More > History). | Has to open a panel or compare two screenshots to know what an undo did. | `item_as` already takes another label: for Undo / Redo show "Undo Delete" from `UndoEntry.label` when it is set (a string read). Unlabelled entries stay "Undo" - do not call `describe_change` per frame, it parses two projects; `HistoryState` caches it if wanted. Then a short toast "Undid: Delete" from the same label. |
| HS-13 | `src/ui/app/menus.rs:28` (`acts_if`); `src/ui/app/mod.rs:2738` | Greyed rows: Cut, Copy, Duplicate, Group, Retime, Transition, Nest... are grey with **no reason even on hover**. Undo, Redo, Split, Delete, Export and Paste Attributes do give one. | It cannot learn that the fix is "select a clip". | Give `acts_if` the reason (`acts_if(ui, on, "Select a clip first", ..)`) and pass it to `on_disabled_hover_text`, as `item_as` does; or widen `enabled_for2`'s `no_selection` arm, which also fixes the palette. 245 `add_enabled` sites, 63 give a reason: do the menus first. |
| HS-14 | `src/ui/app/feedback.rs:127-187` | Toasts sit over the bottom right: the last tracks, the timeline scrollbar, the Mixer / Scopes. They have Copy but no close, and resting the pointer on them keeps them up. Info toasts ("GPU preview: ...") appear at start. | Covered clips cannot be clicked for 5-12 s, and trying to click them prolongs it. | Add an x with `markers_ui::x_button` in the toast's button row, removing it. |
| HS-15 | `src/ui/app/jobs.rs:379`, `:427`, `:448`; `src/media/proxy.rs:83` | A failed proxy goes to stderr only. It has no "failed" memory: the file is still a candidate, so it reads "proxy queued" and is tried again on the next scan. With no ffmpeg nothing starts, and the badge still says "proxy queued". | Looks like work that is still coming; an agent waits for ever. | Remember failed sources for the session, skip them in the candidates, and `push_toast` the error once (`ToastKind::Error`). Say "ffmpeg not found" once when `ffmpeg_exe()` is None and something is queued. |
| HS-16 | `src/ui/app/timeline_pane.rs:30-72`, `src/ui/tools.rs:980`, `:1153`, `src/ui/media_bar.rs:280-342`, `src/ui/titlebar.rs:69`, `src/ui/app/quick_export.rs:224` | The most used controls are icons only (list below). Names are in tooltips. | Each unknown icon costs a hover and a screenshot; Slip vs Slide, Ripple vs Rolling, Linked vs Auto Close Gaps are not standard pictures. | One setting, Settings > Appearance > "Button names" (default off), copied to egui temp data each frame like `titlebar::set_palette`; `tools::icon_button`, `titlebar::panel_toggle_button` and `pc::icon_button` then add the name. Pass the name explicitly (`PanelTool.name`, `Action::label()`): do not parse the tooltip. The timeline row has ~900 px free at 1280 on Edit; the Audio page's is half that, so names go first when it is narrow. |

## Polish

| id | file:line | what it shows | fix |
|---|---|---|---|
| HS-17 | `src/settings.rs:1308` | The Audio page hides video tracks with no sign of it; only the header's right-click has "Show Video Tracks". | A weak "Video tracks hidden" button at the end of the rows that queues `ToggleShowVideoTracks`. |
| HS-18 | `src/ui/preview.rs:1437-1444` | Resting on an Effect row or a Transition card puts a preview in the viewer, marked only by a small accent "preview" straight on the picture. A check screenshot taken with the pointer on a card shows the preview, not the project. | Put the word on the dark pill `buffer_note` uses (`:1516`). |
| HS-19 | `src/ui/inspector.rs:1069` | The clip's Enabled eye is drawn the same way on and off apart from the slash. | Pass `!clip.enabled` as `active`, as the track eye does. |
| HS-20 | `src/ui/confirm.rs:120` | Save / Discard / Cancel is a plain window with no dimming; the editor behind stays live, and Enter / Esc do nothing here. | Keep it non-modal; accent-fill the first button (as `export_ui::accent_button`) and take Esc = Cancel. |
| HS-21 | `src/ui/jobs_ui.rs:163` | Rare: a job that fails between the frame's snapshot and `finish_export` in that same frame is logged as Done. | Have `finish_export` write the result itself (comes free with HS-01). |
| HS-22 | `src/ui/source_ui.rs:297` | Insert and Overwrite in the Source bar are two bare arrows. | Use the text argument that is "" today: "Insert", "Overwrite", when there is room. |

## Icon-only controls

"Text" = earns a permanent label where there is room. "Option" = behind HS-16. "Fine" = a standard glyph.

| where | controls | verdict |
|---|---|---|
| Title bar | Quick Export, Script Editor, Performance, Jobs (count or tick + icon), Home (app icon) | Text: Quick Export, Jobs. Option: the others. All have a menu or palette way; Home is also File > Home. |
| Timeline toolbar tools | Selection, Ripple / Rolling, Slip / Slide, Razor, Hand / Zoom | Option (first priority). The group list opens by right-click or a hold, with names; the corner mark is the only hint. |
| Timeline toolbar toggles | Snapping, Linked Selection, Auto Close Gaps, Assistant Follow | Option. The first three are also named, ticked rows in the Timeline menu. |
| Timeline toolbar right | -, +, Zoom to Fit | Fine; Option for Fit. |
| Track header | Lock, Hide / Mute, Solo | Fine (state is lit; named in the right-click menu). |
| Preview rail | Select, Crop, Text, Shape, Draw, Mask | Option. |
| Transport | { } marker, previous / next cut, +-10 s, frame step, Loop, Reverse, full screen | Option for the marks, marker, cuts, Loop, Reverse; rest Fine. All but +-10 s, Loop and Reverse are named in menus. |
| Source bar | Insert, Overwrite | Text (HS-22). |
| Library | Import Folder (next to a labelled Import) | Option; also File > Import. |
| Inspector | Enabled eye, X/Y link chain, key previous / ring / next / reset | Fine; keys are repeated in the right-click menu. |
| Mixer strip | Mute, S, key diamonds | Fine. |
| Markers, effects, planner, zones, assistant | the x (always drawn, red on hover) | Fine. |
| Player | Shuffle, Previous, +-10, Next, Loop, Reverse, captions, volume, full screen, mini, More, Open in Editor | Option; nearly all are named in the right-click menu. |

## Already works: do not rebuild

- **Clip handles are always drawn**: fade handles and ramps (`timeline/mod.rs:1191-1206`), the volume line (`:1170`). Fade and Volume are number fields in the Inspector.
- **Page, tool and pane tab**: accent fill on the page switcher (`layout_ctl.rs:575`), active tool and toggles (`tools.rs:1383`), front tab (`layout.rs:1617`), pinned-tab icon (`:1706`), panel buttons lit while open (`titlebar.rs:69`).
- **Selection elsewhere**: Library row and tile, Clips strip, cue, zone, gap (hatched), track header, Gallery card, export preset card. With one clip selected the Inspector gives name, track, start and length; with none it says "Project". Viewer handles are always on for a selected clip.
- **Locked lane** hatched and its padlock lit; hidden / muted track button lit, name dimmed (`timeline/mod.rs:930`, `header.rs:106-126`).
- **Everything behind right-click has the same named, ticked menus** (`ui::menu`): track header, tab, clip, card, player.
- **Gallery without dragging**: a click applies / places; right-click has "Apply to selection" with a reason when disabled (`gallery.rs:2348-2362`). Hover is preview only, and the open menu gives the same preview.
- **Progress**: the Rendering pane opens by itself when an export starts (`render_pane.rs:90`); Jobs lists bar, ETA, Cancel, reorder and stalled exports, and its button shows a count; badges for "Pre-rendering" / "Building proxy NN % - file" (`preview.rs:1894`), "Buffering", Library "Loading...", "proxy NN %", "OFFLINE", "N files missing" + Relink.
- **Toast buttons are not the only way**: Undo is Ctrl+Z / Edit > Undo; only an export's result lacks one (HS-01). Same-text toasts merge.
- **Keyframe state**: ring = not keyed, hollow = keyed, filled = key here (`ui/mod.rs:354`). Previous / next arrows and reset hold fixed slots.
- **Source vs Preview transport**: the Source monitor has an accent outline while it owns Space (`source_ui.rs:469`).
- **Home page**: every row has visible Rename / Open Folder / Open buttons; cards are named.
- **History panel** lists named steps with restore; script editor marks unsaved with a dot; filter button shows how many filters are on.
- **Multicam angles, Object Mask strip, playback health chip**: always-visible words and numbers.

## Order to do them

HS-01, HS-02, HS-04, HS-03, HS-07, HS-06, HS-05, HS-10, HS-13, HS-12, then HS-16 and the rest. HS-02, 04, 06, 07 and 10 are a few lines each.

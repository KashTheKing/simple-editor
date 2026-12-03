# Simple Editor: make it simple again

_Planned 2026-12-03 on `plans/simplicity`, cut from `origin/develop`. Plan only: no code here. Integration
happens later, locally on Windows, on `release/1.3.1` (1.4.0), which is ahead of `develop`, so every
`file:line` below must be re-checked against that branch before a change starts._

## Why this plan exists

Kash's verdict: the editor no longer feels simple. Three complaints, each one checked against the code:

1. **Timeline controls feel iffy.** The wheel scrolls up and down, and zoom needs Ctrl+wheel
   (`src/ui/timeline/mod.rs:718-742`), so you reach for the slider, the `+`/`−` buttons, `Shift+Z` or the
   Zoom tool all the time. The view only fits itself when a project opens or a sequence tab changes
   (`src/ui/app/mod.rs:1424`, `src/ui/app/timeline_tabs.rs:73`). The slider runs from 0.5 to 2000 px/s
   (`src/ui/app/timeline_pane.rs:67`), so one nudge jumps a long way. Dragging on the ruler only scrubs
   (`mod.rs:1940-1952`), so you can't drag a range. A plain click on empty lane space selects a gap,
   not nothing (`arm.rs`, `Zone::Lane`). A click on a clip's bottom strip splits it (`arm.rs`,
   `Zone::BodyBottom => SplitAt`). Trim handles are 6 px wide (`EDGE_W`, `mod.rs:67`).
2. **Far too many panels.** It isn't quite 100, but it's close enough to feel like it. The counts
   are below.
3. **It's hard to see what's going on.** There's no status bar. Selection, the active tool, snapping,
   ripple and caching each show up in a different place, or nowhere.

The good news: almost everything needed already exists as an `Action`, a `Pane`, a `Settings` field or a
gesture row. Most of this plan **moves, hides, renames and sets defaults**. It adds very little.

## Constraints this plan keeps (from goals.md, notes.md and earlier decisions)

- Hide, don't delete. Every `Pane`, `Action`, MCP tool and `ToolDef` row stays. Hidden panes stay
  reachable from the Window menu, the `+` on a tab bar, Ctrl+K and right-click.
- Labels are plain names. Explanations go in tooltips only, never as a `- explanation` tail.
- Text that points at another pane is a button that opens it.
- Buttons that open panels toggle, and stay highlighted while the panel is open (`titlebar::panel_toggle_button`).
- Lists use aligned rows with drag handles (`ui::list_rows`).
- Playback must never stutter. Nothing here adds UI-thread work on a playing frame. New indicators read
  state the engine already publishes.
- Never show an "Experimental" badge. No vendor names in assistant-facing text.
- egui stays at 0.33. No new crates. Every PR reports its size delta (`scripts/size.ps1` in the release step).
- Pages stay, and so do per-page layouts that users can rearrange, undock and reset. This plan changes
  **defaults** and **what is visible first**, not the docking system.

## The real inventory today (develop @ plan time)

| Thing | Count | Where |
|---|---|---|
| Pages in the top bar | **7**: Media, Plan, Edit, Animate, Color, Audio, Export (plus a "One window" mode) | `layout.rs:30` `PAGES` |
| `Pane` variants | **39** (38 live + the retired `Tools`), plus any number of `Plugin(n)` panels | `layout.rs:96-203` |
| Window menu pane rows | **33** (23 main + 10 under More), plus Pages ▸, Layout ▸, Move to window ▸, Plugins, Scripts ▸ | `app/menus.rs:33-77, 477-509` |
| Visible tabs on each page's default | Media 4, Plan 14, Edit 7, Animate 5, Color 9, Audio 12, Export 5 = **56 tab instances** | `layout.rs:526-707` |
| Tabs hidden behind every page (via `stack_unplaced`) | about 31 per page | `layout.rs:753` |
| Top-bar buttons | 7 menus + 7 page tabs + Jobs, Script Editor, Performance, Quick Export, error icon | `app/menus.rs:147-196` |
| Menu-bar entries (rough count from `menus.rs`) | File 31 / Edit 18 / Clip + Cleanup 41 / Timeline 36 / Playback 14 / Window 13 + 33 panes + 7 pages / Help 6 = **≈199 rows, 24 submenus** | `app/menus.rs:199-649` |
| Timeline toolbar | 5 tool groups (Selection, Ripple/Rolling, Slip/Slide, Razor, Hand/Zoom) + Snap, Linked, Auto Close Gaps, Assistant Follow + Zoom out, slider, Zoom in, Fit = **16 controls** | `tools.rs:1060`, `app/timeline_pane.rs:19-86` |
| `Tool` enum | **17** tools (8 on the timeline toolbar, 4 on the viewer rail, 5 key- or palette-only) | `tools.rs:24-59` |
| Clip right-click menu | **53** action rows + **19** submenus | `timeline/menus.rs:244-441` |
| Track header right-click | about 12 rows (Remove, Hidden/Muted, Solo, Locked, Ripple (Sync), Magnetic Track, Effect Zone, Rename, Duplicate, Waveform ▸, Auto Fade, Micro-fades) | `timeline/header.rs:140-200` |
| Gap behaviours that overlap | **3**: global Auto Close Gaps, per-track Ripple (Sync), per-track Magnetic Track | `timeline_pane.rs:40`, `header.rs:158-162` |
| Modifier gestures in the frozen table | 14 zones, each with up to 6 modifier rows | `timeline/arm.rs` |
| Actions | **286** (137 with a default key) | `hotkeys.rs` `actions!` |
| Settings window tabs | **12**: General, Add-ons, Performance, Capture, Export, Hotkeys, Appearance, Assistant, Social, Permissions, Metadata, Stock | `settings_ui/mod.rs:179-190` |
| Gallery tabs | **14** | `gallery.rs:50` `GalleryTab` |
| Inspector sections | **20** kinds (Transform, Blend and fades, Audio, Text, Color, Time Remap, Shape, Mask, Path, Asset, Remove Background, Labels, Fields, Visualizer, Thread, HTML, Camera, Mouse, Preview, Parameters) | `inspector*.rs` `fold`/`section` |
| App status bar | **none** | (no bottom panel outside Export and the Assistant) |

**What a new user sees on the Edit page today:** 4 tile groups, 7 tabs (Library, Gallery | Source,
Preview | Inspector, Clips | Timeline), 7 page tabs, 7 menus, 4 top-right buttons, a 16-control
timeline toolbar, the viewer's tool rail and transport, and a `+` on every tab bar that leads to 31 more panes.

---

## A. Timeline controls (changes 1-22)

### Zoom that takes care of itself

**1. Plain wheel zooms around the cursor; Shift+wheel scrolls sideways; Ctrl+wheel scrolls up and down.**
- What: swap the wheel mapping in the timeline's scroll block. Plain wheel feeds `zoom_by` anchored at
  the pointer, with a gentle per-notch factor (about 1.15). Trackpad pinch keeps zooming, and a two-finger
  horizontal swipe keeps panning. Settings ▸ General gets "Mouse wheel on the timeline": Zoom (default) /
  Scroll, for anyone who wants the old way.
- Why simpler: the most common timeline move (look closer here) becomes one gesture, no modifier.
  Every consumer editor works like this. Vertical scrolling is rare once track heights fit (change 4).
- Files: `src/ui/timeline/mod.rs` (718-742), `src/settings.rs`, `src/ui/settings_ui/general.rs`, `docs`/`website` shortcuts page.
- Size: **S**

**2. Smooth zoom.** Animate `state.zoom` toward a target over about 120 ms instead of jumping, keeping the
anchor time pinned each frame. It requests repaints only while the animation runs, so idle stays at 0 %.
- Why simpler: you can see where you are going, so you stop overshooting and correcting.
- Files: `src/ui/timeline/mod.rs` (`TimelineState::zoom_by`, new `zoom_target`), `timeline/tests.rs` (`assert_no_idle_repaint_timeline` stays green).
- Size: **S**

**3. Auto-fit while the edit is short.** While the user hasn't zoomed by hand since the last fit, refit
whenever the content length changes (an import, a delete, a paste) or the pane is resized. The first manual
zoom turns auto-fit off until the next Fit (`Shift+Z`) or a double-click on the ruler (change 8).
- Why simpler: a first-timer never needs to zoom at all to see the whole edit. A power user's zoom is
  never fought.
- Files: `src/ui/timeline/mod.rs` (`TimelineState`: `auto_fit: bool`), `src/ui/app/timeline_pane.rs`, `src/ui/app/actions.rs` (`ZoomFit`).
- Size: **S**

**4. Auto-fit track heights.** When the tracks are shorter than the lanes, grow them evenly (up to
the max) so the lanes are full. When they are taller, shrink them toward a readable minimum before the
vertical scrollbar appears. A track a user sizes by hand keeps its height.
- Why simpler: no empty grey area under two tracks, and no scrolling to find A3.
- Files: `src/ui/timeline/mod.rs` (track layout), `src/model` (`Track.height` stays the user value; a `manual_h` flag).
- Size: **M**

**5. Zoom to selection (`Z`) and zoom to playhead.** `Z` frames the selected clips, or the In→Out range
when nothing is selected, with a 10 % margin. Pressing `Z` again returns to the previous view (a one-step view stack).
- Why simpler: "look at this bit" becomes one key, not slider plus scroll.
- Files: `src/hotkeys.rs` (new `ZoomToSelection` row takes `Z` from `ToolZoom`; check `reserved_chords_are_free`), `src/ui/app/actions.rs`, `src/ui/timeline/mod.rs`, a `ToolDef` row in `src/ui/app/tools_timeline.rs`.
- Size: **S**

**6. Replace the zoom slider with a zoom readout plus Fit.** The toolbar's right end becomes `[Fit] 0:00–1:24`:
a Fit button plus the visible time span as text (click it for a menu: Fit, Selection, 5 s, 30 s, 2 min, 10 min).
`Ctrl+=` / `Ctrl+-` stay. The slider and the `+`/`−` buttons go (their Actions stay).
- Why simpler: fewer widgets, and the readout tells you what you are looking at in plain time.
- Files: `src/ui/app/timeline_pane.rs` (19-86), `timeline_pane.rs` tests (`toolbar_buttons_push_their_actions`).
- Size: **S**

**7. Follow the playhead by paging, not by losing it.** While playing, when the playhead reaches 90 % of the
view, page so it lands at 10 %. Today `follow_playhead` already exists; make paging the default, show a
small "Following" chip when it is on, and turn it back on with one click when the user has panned away.
- Why simpler: you never lose the playhead and never wonder why the view stopped moving.
- Files: `src/ui/timeline/mod.rs` (`follow_playhead`, `user_panned`), `src/ui/app/timeline_pane.rs`.
- Size: **S**

**8. Double-click the ruler's empty area = Fit.** Matches double-click a tab to maximise.
- Files: `src/ui/timeline/mod.rs` (ruler response). Size: **S**

### Range and area selection

**9. Drag on the ruler sets In and Out.** Dragging on the ruler paints a range, which becomes In→Out on
release. A click without moving still seeks, and the playhead follows the drag end so you see the frame.
The existing In/Out marker drags (`RulerInOutDrag`) keep working. Esc while dragging cancels.
- Why simpler: setting a range is the first step of Lift, Extract, Export range, Loop and Render. Today it
  needs `I`, a move, then `O`.
- Files: `src/ui/timeline/mod.rs` (scrub block 1940-1952), `src/ui/timeline/arm.rs` (new `Zone::Ruler` row + test), `src/ui/cheatsheet.rs`.
- Size: **M**

**10. Click on empty lane space deselects; the gap select moves to a double-click.** Today a plain click
on a gap selects the gap (`Zone::Lane => GapSelect`), so "click away to deselect" leaves a hidden
selection that Delete then acts on. Single click = deselect, double-click a gap = select it, right-click a
gap = Close Gap (already there).
- Why simpler: click-away-to-clear is universal, and Delete never does something unseen.
- Files: `src/ui/timeline/arm.rs` (Lane row + its test), `src/ui/timeline/mod.rs` (1956-1983).
- Size: **S**

**11. Box-select from anywhere on empty space, across tracks, with a live count.** The rubber band already
exists (Round 3). Start it from gaps *between* clips too, not only true empty lanes. Show "3 clips" next to
the band while dragging. Shift still adds to the selection.
- Why simpler: what you will select is visible before you let go.
- Files: `src/ui/timeline/mod.rs` (rubber band), `src/ui/timeline/gestures.rs`.
- Size: **S**

**12. Select to end, one click away.** Put "Select to End" (`SelectForward`, key `A`) and "Select to Start"
(`Shift+A`) in the clip and empty-lane right-click menus, and make the Track Forward tool reachable from
there instead of from its own toolbar slot. Alt+click on empty lane = select everything after that time on
that track.
- Why simpler: the "push everything later" job has a visible home, with no tool switch.
- Files: `src/ui/timeline/menus.rs`, `src/ui/timeline/mod.rs`, `src/ui/timeline/arm.rs` (Lane Alt row).
- Size: **S**

**13. Range on the lanes, too.** Ctrl+drag on empty lane space (a free row in `arm.rs`'s Lane zone today)
sets In/Out instead of box-selecting, and the range shades across every track.
- Why simpler: you can mark a range right where you are looking, not only on the thin ruler.
- Files: `src/ui/timeline/mod.rs`, `src/ui/timeline/arm.rs`. Size: **M**

### Simpler trimming, moving and cutting

**14. Remove click-to-split on a clip's bottom strip.** `Zone::BodyBottom => SplitAt` cuts a clip when you
click its lower part, a classic "where did that cut come from?" accident. Cutting stays on `C`/Razor, `Ctrl+K`/`S`
split at the playhead, and the right-click menu. Keep the row behind a setting (Settings ▸ Timeline ▸ "Click a
clip's bottom edge to split", off) instead of deleting it.
- Why simpler: a click selects, always. Nothing destructive hides behind a hover zone.
- Files: `src/ui/timeline/arm.rs` (BodyBottom row + test), `src/ui/timeline/mod.rs` (hairline paint), `src/settings.rs`.
- Size: **S**

**15. Bigger trim handles that scale with the clip.** Raise `EDGE_W` from 6 to 10 points, and show a visible
bracket handle on hover. For clips narrower than 3 handles, put the trim zones outside the clip on the gap
side so short clips stay movable.
- Why simpler: you can grab an edge without pixel-hunting, and short clips don't turn all-edge.
- Files: `src/ui/timeline/mod.rs` (`EDGE_W`, hit-testing), `src/ui/timeline/paint.rs`.
- Size: **S**

**16. A trim/move tooltip that says what is happening.** While dragging, a small label at the pointer reads
`Trim −0:00:12` / `Ripple +4 frames` / `Move to V2 · 0:14.20` / `Roll`, plus `snapped to Playhead`
when snapped. This replaces needing to know the modifier table.
- Why simpler: the modifier gestures stop being invisible; you see the mode you are in.
- Files: `src/ui/timeline/gestures.rs`, `src/ui/timeline/paint.rs`. Size: **S**

**17. Show the modifier choices on hover.** Hovering an edge with Ctrl/Alt/Shift held changes the cursor
(already partly there) **and** the hover tooltip names it: "Ctrl: Ripple · Alt: Roll · Shift: Speed". It
appears after 600 ms, once per session per zone, then only on modifier press.
- Why simpler: the pro depth is one key away and discoverable, which is the "Progressive Fluidity" rule.
- Files: `src/ui/timeline/mod.rs`, `src/ui/timeline/arm.rs` (a `describe()` per row). Size: **S**

**18. One gap behaviour instead of three.** Today the global Auto Close Gaps toggle, per-track Ripple
(Sync) and per-track Magnetic Track overlap. Show **one** per-track toggle in the header right-click, named
"Close gaps automatically", and default it on for V1 only (the goals.md rule: main track magnetic,
secondary tracks position-locked). The global toolbar toggle leaves the toolbar; its Action stays and
reads as "Close gaps on every track". Ripple (Sync) stays under the header right-click ▸ Advanced ▸.
- Why simpler: one concept, one place, a safe default that never desyncs music or B-roll.
- Files: `src/ui/timeline/header.rs` (140-200), `src/ui/app/timeline_pane.rs`, `src/model/ops/tracks.rs`, `src/settings.rs` (migration keeps old values).
- Size: **M**

### Clearer snapping

**19. Name what you snapped to.** The accent guide line already paints before release. Add a small tag at its
top, "Playhead", "Clip edge", "Marker" or "In", from the `SnapKind` the engine already returns. Holding the snap key (`S`) during
a drag suspends snapping for that drag only (Ctrl, Alt and Shift are taken by the modifier table), and
a tap still toggles it.
- Why simpler: snapping stops feeling random, which is goals.md's #1 thing to avoid.
- Files: `src/ui/timeline/snap.rs` (return the kind to gestures), `src/ui/timeline/gestures.rs`, `src/ui/timeline/mod.rs` (guide paint 1933-1941).
- Size: **S**

**20. Fewer modes and tools on the toolbar.** The timeline toolbar keeps **Select, Razor** and a **Snap**
toggle. Ripple/Rolling, Slip/Slide and Hand/Zoom move into one "More tools ▾" button (the same groups and
the same keys as today: Rolling `N`, Slip `Y`, Hand `H`; `Z` moves from the Zoom tool to Zoom to selection
per change 5, and the Zoom tool keeps its Action, unbound). Linked Selection moves to the toolbar right-click and the Timeline
menu. Assistant Follow moves to the Assistant pane's own header. Every tool tip keeps its "what dragging
does" second line (`panel_tool_does`).
- Why simpler: two tools cover 95 % of cutting. The other six are modifier gestures on Select anyway
  (`arm.rs` maps each tool to a modifier), so they are a shortcut, not a requirement.
- Files: `src/ui/tools.rs` (`PANEL` 1060-1075, `hidden_tools` default), `src/ui/app/timeline_pane.rs`, `src/ui/assistant_ui.rs`, `src/hotkeys.rs` (Zoom tool key).
- Size: **S**

### Bigger, clearer hit targets (folded into the above, plus)

**21. Track header buttons at 24 × 22 with labels on hover; Solo shown only on hover or when on.**
Today mute/eye, lock and an `S` text button share a narrow header. Make each 24 × 22 (like the toolbar's),
keep the track name the biggest element, and hide Solo until hover unless it is on.
- Files: `src/ui/timeline/header.rs` (16-130). Size: **S**

**22. A taller ruler (22 → 28 pt) with the time under the pointer.** Easier to hit for scrubbing and the new range drag, and the hover time
answers "where am I" without reading ticks.
- Files: `src/ui/timeline/mod.rs` (`RULER_H`, ruler paint). Size: **S**

---

## B. UI changes (changes 23-38)

**23. Clip right-click: 12 rows, then More ▸.** Today it has 53 rows and 19 submenus. The first level becomes:
Cut, Copy, Paste · Delete, Ripple Delete · Split, Duplicate · Speed ▸ · Add Transition · Disable · Label ▸ ·
**More ▸** (Group, Transform, Video, Audio, Nest, Container, Transcript, Effects, Source, Attributes, Inline
Keyframe Graph and the rest, grouped as today). The context decides what is first: an audio clip shows
Volume ▸ instead of Transform.
- Why simpler: the menu fits on screen and the top 10 verbs are where the eye lands.
- Files: `src/ui/timeline/menus.rs` (244-441). Size: **M**

**24. Track header right-click: 6 rows, then Advanced ▸.** Rename, Hide/Mute, Lock, Close gaps automatically,
Duplicate Track, Remove Track · Advanced ▸ (Solo, Ripple (Sync), Effect Zone, Waveform ▸, Auto Fade, Micro-fades).
- Files: `src/ui/timeline/header.rs`. Size: **S**

**25. Empty-lane and ruler right-click lead with the range verbs.** Empty lane: Paste, Select to End, Close Gap,
Add Track. Ruler: Mark In, Mark Out, Clear In/Out, Add Marker, Fit, View ▸.
- Files: `src/ui/timeline/mod.rs` (1869-1890, 2083). Size: **S**

**26. Menu bar: 5 menus.** File, Edit, Clip, View (was Window + Playback's view rows + Timeline's zoom rows),
Help. Timeline ▸ items move under Clip ▸ and Edit ▸ (Mark, Lift, Extract, Trim) and Playback ▸ under View ▸ Playback ▸
(Space, JKL and the keys are where people actually play). Each menu ends at about 15 rows; the long tails go into
submenus named by task (Clean up ▸, Auto ▸, Interchange ▸).
- Why simpler: 199 rows across 7 menus become fewer than 80 visible rows across 5.
- Files: `src/ui/app/menus.rs` (147-649), `docs`/`website` interface page. Size: **M**

**27. The Window menu (becomes View ▸ Panels) lists 8 panels; the other 30 sit under More panels ▸.** The 8:
Library, Gallery, Preview, Inspector, Timeline, Mixer, Captions, Export. More panels ▸ is alphabetical, with a
search box at the top (the palette's filter) because 30 is too many to scan.
- Files: `src/ui/app/menus.rs` (`MAIN_PANES`/`MORE_PANES` 33-77). Size: **S**

**28. Top-right buttons: one Activity button instead of four.** Jobs indicator, Performance, Script Editor and
Quick Export become: **Export ▸** (a split button: click = Quick Export, arrow = the Export page) and one
**Activity** toggle that opens a popover with jobs, renders, proxies and performance in one list (it opens the
Jobs pane on "Show all"). Script Editor moves to View ▸ Panels ▸ More (it stays a toggle there). The error icon stays.
- Why simpler: two buttons, both obvious. The toggle rule (highlighted while open) is kept.
- Files: `src/ui/app/menus.rs` (178-194), `src/ui/app/jobs_pane.rs`, `src/ui/app/perf_ctl.rs`, `src/ui/app/scripts_ctl.rs`, `src/ui/app/quick_export.rs`.
- Size: **M**

**29. Settings: 5 tabs visible.** General, Editing (new: wheel, snap, gaps, follow selection, split-click),
Appearance, Shortcuts (Hotkeys renamed), Export. The other 7 (Add-ons, Performance, Capture, Assistant, Social,
Permissions, Metadata, Stock) go under an "Advanced ▾" tab that opens a list of them. A search box at the top
of Settings finds any setting by name and jumps to its tab.
- Files: `src/ui/settings_ui/mod.rs` (170-210), each tab file, `src/settings.rs` (no field changes). Size: **M**

**30. Gallery: 4 tabs first, the rest behind More ▾.** Effects, Transitions, Titles, Looks show first;
LUTs, Captions, Speed Ramps, Templates, Key Blocks, Animate, Sounds, Audio Animate, Audio Transitions,
Audio Effects and Visualizers sit under More ▾. On the Audio page the four flip to Sounds, Audio Effects,
Audio Transitions, Visualizers (that switch already exists, `switch_page`).
- Files: `src/ui/gallery.rs` (`GalleryTab` tab strip), `src/ui/app/gallery_ctl.rs`. Size: **S**

**31. Inspector: show only what the selection has, with the first section open.** Already primary-first;
tighten it. Sections that don't apply never render (no empty folds). Rare sections (Time Remap, Remove
Background, Fields, Thread, HTML, Camera, Mouse, Parameters, Labels, Asset) go into one "More" fold at the
bottom, closed. Nothing selected shows the project card (change 47).
- Files: `src/ui/inspector.rs` (1170-1540), `src/ui/inspector_audio.rs`. Size: **M**

**32. Default tool rail on the viewer: 4 buttons.** Select, Crop, Text, Shape ▾. Draw and Mask go into the
Shape ▾ flyout's bottom rows (their keys stay).
- Files: `src/ui/tools.rs` (rail), `src/ui/app/preview_pane.rs`. Size: **S**

**33. Empty states that do the next step.** Empty timeline: one big "Import media" button plus "or drop
files here" (the text exists, `mod.rs:1693`; make the button real). Empty Library: Import media, Import folder
(exists, `library.rs:1678`), and Record screen / Record voice as buttons that open those panes. Empty Inspector: the
project card. Empty Mixer: "Add a bus" button. Each one is a button, never a sentence pointing elsewhere.
- Files: `src/ui/timeline/mod.rs`, `src/ui/library.rs`, `src/ui/inspector.rs`, `src/ui/mixer_ui.rs`. Size: **S**

**34. Three first-run hints, then silence.** On a first project only: "Drag a clip here" (timeline), "Scroll to zoom,
drag the ruler to pick a range" (first hover on the timeline), "Press Space to play" (preview). Each hint is a small
dismissable chip, shown once, stored in `Settings.hints_seen`. No modal tour.
- Files: `src/ui/onboarding.rs`, `src/settings.rs`, `src/ui/timeline/mod.rs`, `src/ui/preview.rs`. Size: **S**

**35. Plain labels sweep.** Rename the leftovers that need knowing the code: "Presets" is already "Gallery",
but "Platform Emulator" becomes "Device Preview", "Find a Reference" becomes "References", "Project Context" becomes
"Project Notes", "Rendering" becomes "Export Progress", "Ripple (Sync)" becomes "Keep in sync", "Magnetic Track"
becomes "Close gaps automatically" (change 18). The `Pane::title` strings change, not the serde names.
- Files: `src/ui/layout.rs` (362-405), `src/ui/timeline/header.rs`, docs. Size: **S**

**36. Toolbar tooltips carry the key, menus carry the key; buttons never do.** Keep `tip()` as the one
formatter (`timeline_pane.rs:9`). Audit the other panes for hard-coded key strings and switch them to `menu::shortcut`.
- Files: `src/ui/app/*_pane.rs`, `src/ui/*.rs` (grep for `"(Ctrl+`). Size: **S**

**37. Defaults that suit a first-timer.** Snap on; Linked selection on; follow-selection tab switching on (it is);
wheel zooms; proxies "Auto"; overview strip off; detailed waveforms off; Assistant Follow off; one video and two
audio tracks in a new project (not more).
- Files: `src/settings.rs` (`Default`), `src/model` (new project). Size: **S**

**38. Ctrl+K and F1 lead with the 20 most-used actions.** The palette's empty query shows a "Common" group
(Split, Ripple Delete, Add Transition, Export, Import, Zoom to selection, Mark In/Out, Add Text, Speed…) before
the long list. F1's cheat sheet opens on a "Basics" tab of the same 20, with everything else one tab over.
- Files: `src/ui/palette.rs`, `src/ui/app/palette_ctl.rs`, `src/ui/cheatsheet.rs`, `src/hotkeys.rs` (a `common` flag per row). Size: **S**

---

## C. Layout changes (changes 39-44)

**The proposed default: one Edit page with four areas.**

```
┌ ◧ File Edit Clip View Help ─────── [ Edit ] Color  Audio  Export ─────────── [Activity] [Export ▾] ─ □ ✕ ┐
├──────────────────────────┬─────────────────────────────────────────────┬────────────────────────────────┤
│ Media      Gallery     + │                                             │ Inspector                    + │
│ [search…]   [+ Import]   │                                             │ ● Interview_A.mp4         [on] │
│ ▸ Footage                │               PREVIEW                       │ V1 · 0:12.04 · 0:41.10         │
│   ▪ Interview_A   0:41   │                                             │ ▾ Transform                    │
│   ▪ Interview_B   1:02   │                                             │   Position   0     0           │
│   ▪ B-roll_03     0:09   │                                             │   Scale      100 % 🔗          │
│ ▸ Music                  │                                             │ ▸ Blend and fades              │
│   ♪ Theme.wav     2:14   │ ↖ ⌗ T ◻      00:00:12:04   ⏮ ◀ ▶ ▶ ⏭  Fit ▾ ⛶ │ ▸ Speed                        │
│                          │                                             │ ▸ More                         │
├──────────────────────────┴─────────────────────────────────────────────┴────────────────────────────────┤
│ [↖ Select] [✂ Razor] [More tools ▾]  [⊓ Snap]                          [Fit]  0:00 – 1:24 ▾             │
│      0:00        0:10        0:20        0:30        0:40        0:50        1:00        1:10           │
│ V1 👁 🔒 │ ██ Interview_A ████████████│██ B-roll ██│████ Interview_B ███████████████████              │
│ A1 🔊 🔒 │ ▂▃▅▆▅▃▂▂▃▅▆▅▃▂▂▃▅▆▅▃▂▂▃▅▆▅│            │▂▃▅▆▅▃▂▂▃▅▆▅▃▂▂▃▅▆▅▃▂▂▃▅▆▅▃▂               │
│ A2 🔊 🔒 │ ♪ Theme ▁▁▂▂▃▃▂▂▁▁▂▂▃▃▂▂▁▁▂▂▃▃▂▂▁▁▂▂▃▃▂▂▁▁▂▂▃▃▂▂▁▁▂▂▃▃▂▂▁▁▂▂▃▃▂▂▁▁                        │
├─────────────────────────────────────────────────────────────────────────────────────────────────────────┤
│ 2 clips selected · 0:41.10 · V1, A1   ·   Select   ·   Snap on   ·   V1 closes gaps   ·   ▮▮▮▮▯ cached  ● Ready │
└─────────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

Four areas plus one status line: **Media (Library with Gallery as its second tab) · Preview · Inspector ·
Timeline**. Every other pane is hidden behind the Media tab group, as today's `stack_unplaced` already does.

**39. The Edit page's default becomes the mock-up above.** Drop Source from the viewer group (the Preview
shows a library item when you click it, with an "Add to timeline" button, see change 40). Drop Clips from the
Inspector group. Rename the Library tab "Media".
- Why simpler: 7 visible tabs become 3 (Media, Gallery, Inspector) + 2 single panes (Preview, Timeline).
- Files: `src/ui/layout.rs` (`default_layout`, `viewer_over_timeline` 575-604), layout round-trip tests, `docs-shots.ps1` rows.
- Size: **S**

**40. One viewer: the Preview shows a library clip on click, then goes back.** Single-clicking a library item
shows it in the Preview with a thin "Source: Interview_A · I / O · [Add to timeline]" bar over the transport.
Clicking the timeline or pressing Esc returns to the program. The Source pane stays (hidden), for two-up editors.
- Why simpler: one place to watch, never "which monitor has focus?" (a known trap, see simplify 0a's Space/JKL bug).
- Files: `src/ui/app/preview_pane.rs`, `src/ui/preview.rs`, `src/ui/app/source_ctl.rs`, `src/ui/library.rs`. Size: **M**

**41. Four pages by default: Edit, Color, Audio, Export.** Media, Plan and Animate leave the top bar by default
(their layouts and Actions stay; View ▸ Pages ▸ ticks them back on, and `Settings.pages` already holds the list).
This matches the earlier decision that pages are Edit / Color / Audio / Export.
- Why simpler: 7 page tabs become 4, each one a clear task.
- Files: `src/ui/layout.rs` (`PAGES` stays; a `DEFAULT_PAGES` list), `src/settings.rs` (`pages` default + migration that keeps a user's custom list), `src/ui/app/layout_ctl.rs` (`page_switcher`).
- Size: **S**

**42. Color, Audio and Export pages drop to four areas too.**
- Color: Preview · Inspector (Color section first) on top; Timeline; one bottom strip with **Color Wheels |
  Curves | Scopes** as tabs (today these are three side-by-side tiles plus Nodes and Gallery tabs). Clips
  becomes a tab next to Timeline.
- Audio: Media (audio) · Preview (small) · Inspector (Audio first) on top; Timeline with **Mixer** as a
  right-side tile. Voiceover, Transcript, Subtitles, Beat Aligner and Audio Scopes are hidden tabs (reachable
  with `+`, the Captions button in change 27, or the clip right-click).
- Export: Export settings · Preview · Export Progress on top; Timeline. Performance and Jobs move into the
  Activity popover (change 28).
- Visible tabs: Color 9 → 6, Audio 12 → 5, Export 5 → 4.
- Files: `src/ui/layout.rs` (`color_layout`, `audio_layout`, `export_layout`). Size: **S**

**43. "Reset this page" brings back the new default, and a one-time offer moves old layouts over.** On the first
start with this change: a toast, "The layout is simpler now. [Try it] [Keep mine]", like the pages migration's
"Before update" profile (`migrate_to_pages`). Try it saves the current trees as a profile named "Before simplify".
- Files: `src/ui/app/layout_ctl.rs`, `src/ui/confirm.rs` (toast). Size: **S**

**44. Undocking and splitting stay, but the drop squares only appear after a 6 px drag on a tab.** Today the panels
are unlocked by default, and a click that drifts a little can start a re-dock. A small threshold stops accidental
layout changes without locking anyone out.
- Files: `src/ui/layout.rs` (tab drag, 1490-1600). Size: **S**

---

## D. Panel consolidation (changes 45-50)

### Full current inventory (38 live panes) and where each one goes

| # | Pane (title) | Today | Plan | How you reach it |
|---|---|---|---|---|
| 1 | Preview | visible on every page | **Visible** (one of the 4) | always |
| 2 | Timeline | visible on 6 pages | **Visible** | always |
| 3 | Library | visible on 4 pages | **Visible**, renamed **Media** | always |
| 4 | Inspector | visible on 6 pages | **Visible** | always |
| 5 | Gallery (Presets) | visible on 4 pages | **Visible as a tab** in Media | tab |
| 6 | Source | visible on 3 pages | **Merged** into Preview (change 40); pane hidden | View ▸ Panels ▸ More |
| 7 | Media Browser | visible on 3 pages | **Merged** into Media as a "Browse" switch (it already was the Library's Browse view) | Media header |
| 8 | Clips | visible on 3 pages | **Hidden** tab next to Timeline on Color only | Color page |
| 9 | Mixer | visible on Audio | **Visible on Audio** only | Audio page, View ▸ Panels |
| 10 | Audio Scopes | Audio tab | **Merged** into Scopes as an "Audio" tab | Scopes |
| 11 | Scopes | Color tile | **Visible on Color** as a tab | Color page |
| 12 | Color Wheels (Grade) | Color tile | **Visible on Color** as a tab | Color page |
| 13 | Curves | Color tile | **Visible on Color** as a tab | Color page |
| 14 | Nodes | Color tab | **Advanced** | Inspector ▸ Color ▸ "Node editor" button |
| 15 | Export | Export page | **Visible on Export** | Export page, Ctrl+E |
| 16 | Rendering | hidden | **Visible on Export**, renamed Export Progress | Export page |
| 17 | Jobs | Export tab | **Merged** into the Activity popover; pane hidden | Activity ▸ Show all |
| 18 | Performance | Export tab | **Merged** into the Activity popover; pane hidden | Activity ▸ Performance |
| 19 | Subtitles | Plan, Audio | **Merged** with Transcript into one **Captions** pane (Transcript is already a tab inside it, simplify wave 1) | View ▸ Panels, clip right-click ▸ Transcript |
| 20 | Transcript | Plan, Audio | **Merged** into Captions | as above |
| 21 | Markers | Plan | **Hidden**; markers live on the ruler | ruler right-click ▸ Markers… |
| 22 | Voiceover | Plan, Audio | **Hidden** | Media empty state, File ▸ Record ▸ |
| 23 | Screen Recording | hidden | **Hidden** | File ▸ Record ▸ |
| 24 | Beat Aligner | Plan, Audio | **Advanced** | audio clip right-click ▸ Beats… |
| 25 | Animator | Animate page | **Advanced** | Inspector keyframe ◆ right-click ▸ Animator |
| 26 | Planner | Plan | **Advanced** | View ▸ Panels ▸ More |
| 27 | Moodboard | Plan | **Advanced** | View ▸ Panels ▸ More |
| 28 | Playlists | Media page | **Advanced** | View ▸ Panels ▸ More |
| 29 | Auto-cut | hidden | **Advanced** | Clip ▸ Clean up ▸ |
| 30 | Tracking | hidden | **Advanced** | clip right-click ▸ More ▸ Track motion |
| 31 | History | hidden | **Advanced** | Edit ▸ History… |
| 32 | Assistant | hidden in Inspector group | **Hidden** (toggle button stays) | its own toggle |
| 33 | Project Context | hidden | **Advanced**, renamed Project Notes | Assistant header |
| 34 | Find a Reference | hidden | **Advanced**, renamed References | Media right-click |
| 35 | Device Preview (Platform Emulator) | hidden | **Advanced** | Export page header |
| 36 | Script Editor | hidden + top-bar button | **Advanced** (top-bar button removed) | View ▸ Panels ▸ More, Scripts ▸ |
| 37 | Plugins | hidden | **Advanced** | Help ▸ Add-ons… |
| 38 | Plugin(n) panels | per plugin | unchanged (the plugin decides) | Plugins |

**45. Merge Media Browser into Media.** It already was the Library's "Browse" view (`layout.rs:138-140`).
Bring back the `Project | Browse` switch in the Media header and hide the separate pane.
- Files: `src/ui/library.rs`, `src/ui/app/library_pane.rs`, `src/ui/layout.rs`. Size: **M**

**46. Merge Audio Scopes into Scopes** as a second tab row (Video | Audio). Both readbacks stay gated on "drawn
last frame", so no extra cost while hidden.
- Files: `src/ui/scopes_ui.rs`, `src/ui/audio_scopes_ui.rs`, `src/ui/app/tools_audio_parity.rs`, `src/ui/layout.rs`. Size: **M**

**47. Merge Jobs and Performance into the Activity popover** (change 28), and put a project card in the
Inspector when nothing is selected: name, format, length, frame rate, proxies status, with a "Project settings"
button. The Jobs and Performance panes stay as "Show all" targets.
- Files: `src/ui/app/jobs_pane.rs`, `src/ui/app/perf_ctl.rs`, `src/ui/inspector.rs`. Size: **M**

**48. Subtitles + Transcript become one Captions pane.** One pane, two tabs (Captions | Words). The Pane variants
stay, and both map to the merged drawer, the same way the Gallery absorbed Effects and Transitions (`#[serde(alias)]`).
- Files: `src/ui/subtitles_ui.rs`, `src/ui/app/transcript_pane.rs`, `src/ui/layout.rs`, `src/ui/app/panes.rs`. Size: **M**

**49. An "Advanced panels" home.** View ▸ Panels ▸ More (searchable) plus Ctrl+K are the only lists of the 20
advanced panes. A panel opened from there arrives as a tab in the Media group (never a new split), and closing it
sends it back. Each advanced pane also gets the contextual entry point named in the table, a button where the work is.
- Files: `src/ui/app/menus.rs`, `src/ui/layout.rs` (`reveal` target group), the panes' callers. Size: **S**

**50. The `+` on tab bars lists the 8 common panels first, then "More…".** Today it lists every hidden pane.
- Files: `src/ui/layout.rs` (`top_bar_right_ui`, 1790+). Size: **S**

### Before / after

| | Before | After |
|---|---|---|
| Pages in the top bar | 7 | **4** |
| Visible areas on Edit | 4 tile groups, 7 tabs | **4 areas, 5 tabs** (Media, Gallery, Preview, Inspector, Timeline) |
| Visible tabs, sum over default pages | 56 | **20** (Edit 5, Color 6, Audio 5, Export 4) |
| Panes listed in the Window menu's first level | 33 | **8** |
| Separate panes (excluding plugin panels) | 38 | **33** after 5 merges (Media Browser, Audio Scopes, Jobs, Performance, Transcript), none deleted from the code |
| Top-right buttons | 4 + error icon | **2** + error icon |
| Timeline toolbar controls | 16 | **6** (Select, Razor, More tools, Snap, Fit, span readout) |
| Clip right-click, first level | 53 rows + 19 submenus | **12 rows + More ▸** |
| Menu-bar menus / visible rows | 7 / ≈199 | **5 / < 80** |
| Settings tabs | 12 | **5 + Advanced** |
| Gallery tabs first visible | 14 | **4 + More** |

The fixed number: **four areas on every page** (a left media/tools area, the Preview, the Inspector, the
Timeline) plus one status line. A task never means opening a fifth area: everything else arrives as a tab in
one of the four.

---

## E. Make it obvious what's going on (changes 51-60)

**51. A status line along the bottom of the window.** One 22 pt row, always there, drawn once per frame
from state the app already has. Left to right: selection summary · active tool · snap · gap mode · cache bar ·
playback state. Each part is a button: clicking it does the obvious thing (the tool part opens More tools, snap
toggles snap, the cache part opens Activity). Hidden with View ▸ Status Bar for anyone who doesn't want it.
- Why simpler: the answers to "what's selected, what will this do, is it ready" sit in one row.
- Files: new `src/ui/status_bar.rs`, `src/ui/app/mod.rs` (one `TopBottomPanel::bottom` before the tree), `src/settings.rs`, an `assert_no_idle_repaint_status_bar` test.
- Size: **M**

**52. Selection summary.** "2 clips · 0:41.10 · V1, A1", "Gap · 0:03.00 on V1", "In→Out · 0:12.00",
"3 keyframes on Scale", or "Nothing selected". It reads `selection`, `sel_transitions`, `gap_sel` and In/Out.
- Files: `src/ui/status_bar.rs`. Size: **S**

**53. What will be affected, before you press it.** Hovering Delete, Ripple Delete, Lift, Extract or Split (menu,
toolbar or palette) highlights the clips and the range that will change, on the timeline, using the same outline
paint as linked clips. With a key pressed and held 300 ms (Delete, `;`, `'`) the same preview shows. Ripple Delete
also shades every clip that will shift.
- Why simpler: no surprise ripples; it shows the CapCut "downstream desync" risk before it happens.
- Files: `src/ui/timeline/paint.rs`, `src/ui/timeline/mod.rs` (a `preview_affect` field), `src/ui/menu.rs` (hover hook), `src/ui/app/trim_actions.rs` (a pure "what would this touch" fn shared with the real op).
- Size: **L**

**54. Locked, hidden and muted tracks read at a glance.** A locked track's lanes get a light hatch; a hidden video
track's clips dim to 40 %; a muted audio track's waveform greys. Today only the header icon changes.
- Files: `src/ui/timeline/paint.rs`. Size: **S**

**55. A cache bar on the ruler.** A 2 pt strip under the ruler: green where the playback cache holds frames, amber
where proxies are building, none where it will decode live. The data is already there (`playback.rs` cache spans,
the per-asset proxy status). It is painted from a snapshot the render thread publishes, never by querying the cache
on the UI thread.
- Why simpler: you know if the next play will be smooth without opening Performance.
- Files: `src/playback.rs` (publish `cached_spans` snapshot, throttled to 4 Hz), `src/ui/timeline/mod.rs` (ruler paint), `src/ui/status_bar.rs`.
- Size: **M**

**56. Playback state in words.** The status line's right end: "Ready", "Playing 1×", "Shuttle 2×",
"Buffering 40 %" (the play-gate pill already computes it), "Building proxies 2/5", "Exporting 31 % · 2 min left".
One place, one word, no spinner hunt.
- Files: `src/ui/status_bar.rs`, `src/ui/app/playgate.rs`, `src/ui/app/jobs.rs`. Size: **S**

**57. The active tool shows on the cursor and in the status line.** Razor shows the scissors cursor everywhere over
lanes (partly done, `tool_cursor`), and a non-Select tool tints the status line's tool part in the accent colour so
you can't forget you are in Ripple mode. Esc always returns to Select (already true; say so in the tooltip).
- Files: `src/ui/status_bar.rs`, `src/ui/timeline/mod.rs`. Size: **S**

**58. Page and pane names stay put.** The status line never moves panes, and no new auto-reveal is added. The
"follow the selection" rule (glow, not jump) stays exactly as goals.md describes.
- Files: none (a rule; tested by the existing `Surfaced` tests). Size: **S**

**59. Toasts say what changed and offer Undo, in plain words.** "Deleted 2 clips, closed a 0:03 gap on V1 · Undo".
Audit the op labels (`push_undo_labeled`) so every destructive op names its count and its ripple.
- Files: `src/ui/app/edit_ops.rs`, `src/ui/app/trim_actions.rs`, `src/ui/timeline/mod.rs` (2363-2610 labels). Size: **S**

**60. The timeline title shows what you are editing.** "Main" or "Main ▸ Intro sequence" plus the In→Out length when
a range is set, in the Timeline tab itself (sequence tabs already live there).
- Files: `src/ui/app/timeline_tabs.rs`. Size: **S**

---

## Rollout in waves (quick wins first)

Each wave is one or more PRs off `develop`, then brought onto `release/1.3.1` locally. Every PR: `cargo test`,
`--selftest`, a viewed screenshot through `ui.screenshot`, the perf gate for anything that paints on the
timeline or preview (changes 2, 4, 51, 53, 55), and `docs-shots.ps1` plus `--dump-hotkeys` re-run at the end
of each wave.

**Wave 1: quick wins (all S, about a week, no layout migration)**
1, 3, 5, 6, 8, 10, 14, 15, 19, 20, 21, 27, 30, 33, 35, 37, 41, 42.
Owners: `timeline-ux` (timeline files), `chrome` (menus, layout defaults, gallery).

**Wave 2: range and trim (S/M)**
2, 4, 7, 9, 11, 12, 13, 16, 17, 18, 22, 24, 25.
Owner: `timeline-ux`. Gate: the perf gate on change 2 and 4; `arm.rs` table tests updated row by row.

**Wave 3: panels and layout (M)**
23, 26, 28, 29, 31, 32, 39, 40, 43, 44, 45, 46, 47, 48, 49, 50.
Owners: `chrome` (menus, top bar, settings), `panels` (merges, layout builders, migration toast).
Gate: a layout round-trip test per page, the "Before simplify" profile restores exactly.

**Wave 4: what's going on (M/L)**
51, 52, 54, 55, 56, 57, 59, 60, then 53 last (the only L).
Owner: `status`. Gate: `assert_no_idle_repaint_status_bar`, the perf gate with the cache bar on, 0 dropped frames.

**Wave 5: words and docs**
34, 36, 38, 58, plus the website's interface, timeline and shortcuts pages re-shot.

### Top 10 quick wins

1. Plain wheel zooms around the cursor (1).
2. Auto-fit while you haven't zoomed by hand (3).
3. `Z` zooms to the selection (5).
4. Click on empty lane deselects (10).
5. No more click-to-split on a clip's bottom strip (14).
6. Bigger trim handles (15).
7. The snap guide names what it snapped to (19).
8. Timeline toolbar down to Select, Razor, More tools, Snap, Fit (20 + 6).
9. Four pages by default: Edit, Color, Audio, Export (41).
10. Window menu shows 8 panels, the rest under More (27).

---

## What NOT to do

- **Don't delete features, Panes, Actions or MCP tools.** Hide them, merge their drawers, and keep the serde names
  and `ToolDef` rows (`every_edit_op_has_a_tool` must stay green).
- **Don't add a "Simple mode" / "Pro mode" switch.** That was tried as Dynamic/Granular and superseded. One surface,
  depth one gesture away.
- **Don't make panels jump to follow the selection.** Glow the tab; never re-arrange.
- **Don't put explanations in labels.** "Close gaps automatically", not "Close gaps - clips slide left".
- **Don't add a modal tour, a splash or a blocking first-run wizard.** Three one-time chips at most.
- **Don't touch the playback path for an indicator.** The cache bar and status line read published snapshots;
  nothing locks the cache or decoder from the UI thread.
- **Don't change the frozen modifier table silently.** Every `arm.rs` row change lands with its own test and a
  cheat-sheet line.
- **Don't break saved layouts or keymaps.** Old trees load, old page names map (`page_name`), rebinds survive, and
  the old layout is offered back as a profile.
- **Don't bump egui or add a crate** for the status bar, smooth zoom or popover; egui 0.33 has what's needed.
- **Don't show an "Experimental" badge** on anything this plan adds, and keep vendor names out of assistant-facing text.

## Change count

60 numbered changes (A: 1-22, B: 23-38, C: 39-44, D: 45-50, E: 51-60). Sizes: 43 S, 16 M, 1 L.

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
click its lower part, a classic "where did that cut come from?" accident. Cutting stays on `C` (Razor), `Ctrl+B`
(Split at Playhead), and the right-click menu. Keep the row behind a setting (Settings ▸ Timeline ▸ "Click a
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

**45. Merge Media Browser into Media.** _(Superseded by change 210's Explorer tree; kept for the record.)_ It already was the Library's "Browse" view (`layout.rs:138-140`).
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

---

# Part 2: fifty more (changes 61-110)

_Added 2026-12-03 after the first 60 were approved. Same rules, same grounding: every change names the code it
touches as it stands on `develop`. Part 2 goes past the timeline and the panel count into the places a first-timer
hits next: the viewer, the Library and import, the Inspector, the 44 floating windows, the Export, Color and Audio
pages, and the words and first-run path._

### More inventory, found while writing part 2

| Thing | Count | Where |
|---|---|---|
| Floating windows (`egui::Window::new`) | **44** call sites, about 30 distinct titles (Speed / Retime, Paste Attributes, Find, Go to, Set Keyframe, Set Value, Set Text Style, Import Report, Import URL, Tone Generator, Compress, Convert To…, Burn to Disc, Template Builder, What's New, Welcome…) | `src/ui/**` |
| Window drawers in the registry | 16 | `app/mod.rs:2462` `WINDOW_DRAWERS` |
| Viewer transport (edit mode) | previous / next cut, back 10 s, frame steps, play, forward 10 s, loop, reverse, speed, full screen, Mark In, Mark Out, Add Marker, typed timecode, Zoom ▾ = **about 15 controls** | `ui/media_bar.rs`, `ui/preview.rs:560-700` |
| Viewer right-click checks | 14 (Crop Handles, quality Auto/25/50/100 %, Proxies, Movie Mode (pre-render), Audio Only, Guides, grid sizes, safe zones, background, Snap to Canvas) | `ui/preview.rs:1170-1320` |
| Library right-click rows | 64 menu rows across the asset, sequence, empty-area, filter and view menus | `ui/library.rs` |
| Library header | search · Filter ▾ · View ▾ · Import-folder icon · + Import | `ui/library.rs:1705-1745` |
| Inspector widgets | 27 buttons, 17 sliders / drag values, 10 combo boxes, 5 checkboxes in `inspector.rs` alone | `ui/inspector.rs` |
| Export pane | 13 checkboxes, 6 sliders, platform tiles, an Advanced section | `ui/export_ui.rs` (2,163 lines) |
| Settings ▸ General | 15 checkboxes, 26 buttons | `ui/settings_ui/general.rs` |
| Labels with a bracketed aside | "Movie Mode (pre-render)", "Render Selection (pre-render)", "Render in Place (bake to new asset)", "Blur (censor)", "Mute (censor)", "Slow motion (every frame)", "Cut Tool (Razor)", "Mask Tool (repeat to cycle shape)", "Remove unused (N)" | `hotkeys.rs`, `timeline/menus.rs`, `preview.rs`, `library.rs` |
| Delete keys | `Delete` = "Delete and Close Gap" (ripple), `Backspace` = "Delete and Leave Gap" | `hotkeys.rs:79-81` |

---

## F. Timeline, second pass (changes 61-72)

**61. Delete follows the track's gap setting.** Today plain `Delete` ripples on every track (`RippleDelete`,
"Delete and Close Gap") and `Backspace` leaves a gap. With change 18 in place, `Delete` closes the gap only on tracks
set to close gaps automatically (V1 by default) and leaves it everywhere else. `Backspace` keeps "leave gap", and
Ripple Delete stays in the menu and on `Shift+Delete`.
- Why simpler: deleting a B-roll shot never slides the music under it, which is the CapCut desync goals.md names.
- Files: `src/hotkeys.rs` (labels and the `Shift+Delete` row), `src/ui/app/edit_ops.rs`, `src/ui/app/trim_actions.rs`, `src/model/ops/tracks.rs`, `src/ui/cheatsheet.rs`.
- Size: **M**

**62. Trim to the playhead is on the toolbar's right-click and in the clip menu.** `Q` / `W` (Trim Start / End to
Playhead) already exist and are the fastest way to trim, but nothing on screen mentions them. Add both to the clip
right-click's first level (replacing Disable, which moves to More) and to the hints in change 34.
- Files: `src/ui/timeline/menus.rs`, `src/ui/onboarding.rs`. Size: **S**

**63. Drop from the Media pane lands where the ghost says, and the ghost says how.** While dragging a clip over the
lanes, the ghost carries a word: "Insert" (pushes clips right), "Overwrite" or "New track". It reads `arm`'s Drop rows
(`DropSplice` / `DropOverwrite` / `DropPlaceOnTop` / `DropDefault`). Default (no modifier) = Overwrite on the track under
the cursor, or a new track past the last one, never a surprise insert.
- Why simpler: the four drop rules become visible instead of memorised.
- Files: `src/ui/timeline/mod.rs` (dnd ghost, about 2090-2200), `src/ui/timeline/arm.rs` (Drop rows' `describe()`), `src/ui/timeline/gallery_drop.rs`.
- Size: **S**

**64. "Add to timeline" from the Media pane without dragging.** `Enter` or a double-click on a library item appends it at
the playhead on the first free track (`AppendAtEnd` and `OverwriteAtPlayhead` exist; pick one default and name it
"Add to Timeline"). The item's right-click leads with it.
- Why simpler: drag-and-drop is hard on a trackpad; one key is not.
- Files: `src/ui/library.rs` (item menu `asset_menu` 3147, double-click 3066), `src/hotkeys.rs`, `src/ui/app/library_pane.rs`.
- Size: **S**

**65. One `+ Add track` row under the last track.** A thin row under the lanes with "+ Video" and "+ Audio". Today a
track is added from a header right-click or by dragging past the last row (both stay).
- Files: `src/ui/timeline/mod.rs`, `src/ui/timeline/header.rs`. Size: **S**

**66. Volume lines and fade handles appear on hover or selection only.** Today every audio clip paints its volume line
and fade handles all the time. Show them on the hovered clip and the selected clips; draw the rest flat.
- Why simpler: less to look at, fewer things to grab by accident while moving a clip.
- Files: `src/ui/timeline/paint.rs`, `src/ui/timeline/mod.rs` (1190-1200, 1410-1420). Size: **S**

**67. Keyframe diamonds on the timeline only for the selected clip.** Same rule as 66. The inline keyframe graph
(clip menu ▸ Inline Keyframe Graph) stays opt-in.
- Files: `src/ui/timeline/paint.rs`. Size: **S**

**68. Track height presets: Small, Medium, Large.** Right-click the header column's empty area for the three sizes for
every track at once, plus "Fit tracks" (change 4). Alt+wheel per track stays.
- Files: `src/ui/timeline/header.rs`, `src/ui/timeline/mod.rs`. Size: **S**

**69. Clip names always readable.** Draw the name in a small pill at the clip's left edge, and keep it pinned to the
view's left edge when the clip starts off-screen (a "sticky" label). Drop the name before the thumbnails when space is
short, never the other way round.
- Files: `src/ui/timeline/paint.rs` (974+ sub-pixel rules). Size: **S**

**70. Markers you can hit.** Ruler markers get a 12 px wide hit area (they are hairlines today), the colour of their label,
and their name on hover. `M` adds one (exists); double-click a marker to rename it in place instead of a menu.
- Files: `src/ui/timeline/mod.rs` (marker paint and hit test), `src/ui/timeline/marker_range.rs`. Size: **S**

**71. Transitions from the seam.** Hovering the cut between two touching clips shows a small `+` on the seam: click it to add
the default transition (the `AddTransition` action), drag its edge to set the length. The Gallery stays for picking a type.
- Why simpler: the most common transition (a short dissolve) takes one click where it happens.
- Files: `src/ui/timeline/mod.rs` (Seam zone), `src/ui/timeline/paint.rs`, `src/ui/app/trim_actions.rs`. Size: **M**

**72. View undo.** `Ctrl+Shift+Z` is redo, so give view changes their own small stack: the span readout from change 6
gets "Previous view" (and `Z` toggles back, change 5). Zoom and scroll never go on the edit undo stack.
- Files: `src/ui/timeline/mod.rs` (`TimelineState`: `view_back`), `src/ui/app/timeline_pane.rs`. Size: **S**

## G. Viewer and playback (changes 73-80)

**73. A shorter transport.** Keep: typed timecode, previous cut, play, next cut, Zoom ▾, full screen. Frame steps,
back / forward 10 s, loop, reverse, speed, Mark In, Mark Out and Add Marker move to the transport's right-click (their keys
stay: `←`/`→`, `I`, `O`, `M`, `J`/`K`/`L`). About 15 controls become 6.
- Why simpler: the play button is the obvious thing; everything else is a key the hints teach.
- Files: `src/ui/media_bar.rs` (`Bar.edit` extras), `src/ui/preview.rs` (transport tests 2373, 2978). Size: **S**

**74. Preview quality says "Auto" and stays there.** The viewer's right-click has Auto, 25 %, 50 %, 100 % checks today. Keep
them under a "Playback quality ▸" submenu, and when playback drops frames, the health chip (change 75) offers "Lower
quality" instead of the user having to find it.
- Files: `src/ui/preview.rs` (1195-1205), `src/ui/health_chip.rs`. Size: **S**

**75. The health chip explains itself and offers one fix.** Today Amber reads "Choppy" and opens Performance. Make the chip
say why in one or two words ("Choppy · 4K source") and offer the single best fix as a button: Use proxies, Lower quality,
or Pre-render this part. The Performance pane stays behind "Details".
- Why simpler: the user gets the fix, not a dashboard.
- Files: `src/ui/health_chip.rs`, `src/ui/app/health_ctl.rs`, `src/ui/app/footage_ctl.rs` (`offer_proxies`). Size: **M**

**76. Rename "Movie Mode (pre-render)" to "Pre-render"** with the explanation in its tooltip, and make it a plain check in the
viewer's right-click and in the Playback menu. Same sweep in change 107.
- Files: `src/ui/preview.rs:1209`, `src/hotkeys.rs` (`MovieMode` label). Size: **S**

**77. Viewer right-click: 8 rows.** Over a clip: Fit, Fill, Reset transform, Crop. Always: Playback quality ▸, Proxies,
Guides ▸ (grid, safe zones, social guides together), More ▸ (Audio Only, Background ▸, Snap to Canvas, Pre-render).
- Files: `src/ui/preview.rs` (1170-1320). Size: **S**

**78. Click the viewer to select what you clicked.** A click on the picture selects the top clip under the pointer and its
handles show; a click on empty canvas deselects. Today the handles appear for the selected clip, but picking a clip still
needs the timeline.
- Why simpler: "move this title" starts on the title.
- Files: `src/ui/preview.rs` (canvas hit test), `src/ui/app/preview_pane.rs`. Size: **M**

**79. Space always plays the Program unless you clicked the Source.** One rule, shown by an accent outline around the monitor
that owns Space/JKL. Today the focus owner is invisible (the simplify plan fixed the hidden-Source case; this makes it visible).
- Files: `src/ui/app/preview_pane.rs`, `src/ui/app/source_pane.rs`, `src/ui/preview.rs`. Size: **S**

**80. Full screen is one key and Esc.** `F` (or the transport button) enters full screen; Esc always leaves. The auto-hiding
transport (`ui/autohide.rs`) stays.
- Files: `src/hotkeys.rs`, `src/ui/app/preview_pane.rs`. Size: **S** (check `F` is free first: `reserved_chords_are_free`)

## H. Media and import (changes 81-88)

**81. Drop anywhere imports.** Files dropped on any pane (not just the Library or the lanes) import into the Media pane and, if
the timeline is empty, onto the timeline too. A drop on the Preview of an empty project does the same.
- Why simpler: the first action of every project works wherever the user lets go.
- Files: `src/ui/app/drops.rs`, `src/ui/app/folder_import.rs`. Size: **S**

**82. First import sets the project format, quietly.** When the timeline is empty and the first clip's size or frame rate
differs from the project, match it and say so in a toast with Undo ("Project set to 1080p 30 fps to match Interview_A · Undo").
Today "Resize Media?" is a window.
- Files: `src/ui/app/drops.rs`, `src/ui/app/project_match.rs`, the "Resize Media?" window's caller. Size: **S**

**83. The Import Report opens only when something went wrong.** A clean import shows a toast ("Imported 12 files"); a partial
one shows a toast with "See report". The report window (`ui/import_ui.rs`) stays for problems.
- Files: `src/ui/import_ui.rs`, `src/ui/app/io_ctl.rs`. Size: **S**

**84. Media header: search · Import, and nothing else visible.** Filter ▾ and View ▾ fold into one "⋯" menu next to search
(the filter chips stay, so a filtered list still says so). The separate Import-folder icon becomes a row in Import's arrow.
- Files: `src/ui/library.rs` (`header` 1705-1745). Size: **S**

**85. Library list by default, with three columns.** Name, Duration, Type. Grid stays one click away in ⋯. Today the default
view and the column set depend on settings migrations; pin a sane default for new users.
- Files: `src/ui/library.rs` (`view_menu`), `src/settings.rs`. Size: **S**

**86. Automatic bins on first import: Video, Audio, Images.** Only when the user hasn't made a folder yet, and only as Smart
Bins (filters, not moves), so nothing on disk or in the project tree changes. They vanish once the user makes a folder.
- Files: `src/ui/library.rs` (Smart Bins exist), `src/ui/app/media_sync.rs`. Size: **M**

**87. Library right-click: 8 rows first.** Item: Add to Timeline, Open in Preview, Rename, Reveal in Explorer, Replace, Label ▸,
Delete, More ▸. Empty area: Import…, New Folder, New Sequence, More ▸. Today 64 rows spread over the menus.
- Files: `src/ui/library.rs` (`asset_menu`, `sequence_menu`, `empty_menu`). Size: **S**

**88. Proxies decide themselves.** "Auto" builds proxies only for media the machine can't play smoothly (the footage probe already
knows camera, bit depth and size, `media::footage`), and says so once per project in a toast. The proxy badge stays in the
Library row; the "make proxies?" prompt goes.
- Files: `src/ui/app/footage_ctl.rs` (`offer_proxies`), `src/media/footage.rs` (read only), `src/settings.rs`. Size: **M**

## I. Inspector and effects (changes 89-95)

**89. Every number drags.** Every numeric field in the Inspector is a drag value (drag left/right to change, click to type,
double-click to reset). Most are already `DragValue`; make the rest match and add the double-click reset.
- Files: `src/ui/inspector.rs`, `src/ui/inspector_audio.rs`, `src/ui/inspector_text.rs`, `src/ui/mod.rs` (shared field helper). Size: **S**

**90. Reset per section, not per field.** A small ↺ on each section header resets that section (one undo step). Changed fields
show their value in the accent colour so you can see what differs from the default.
- Files: `src/ui/inspector.rs` (`fold`, `section` 170+). Size: **S**

**91. One keyframe control, one rule.** Each property has one ◆: click = add or remove a key at the playhead; the ◆ is filled
when on a key, hollow when the property is animated but not on a key, absent when not animated. Arrows to jump between keys
appear only on animated properties. The "Set Keyframe" and "Set Value" windows become the ◆'s right-click.
- Files: `src/ui/mod.rs` (keyframe button), `src/ui/inspector.rs`, the Set Keyframe / Set Value windows' callers. Size: **M**

**92. Speed lives in the Inspector.** The "Speed / Retime" window (`Ctrl+R`) becomes the Inspector's Speed section, opened and
scrolled to when `Ctrl+R` is pressed: a percentage, a duration, Reverse, Keep Pitch, and More ▸ for ramps and frame blending.
- Files: `src/ui/retime.rs`, `src/ui/inspector.rs`, `src/ui/app/actions.rs` (`Retime`). Size: **M**

**93. Effects: add by search in the Inspector.** The Inspector's Effects section ends with "+ Add effect" that opens a search
popup over the Gallery's effect list (same data, `gallery.rs`). Dragging from the Gallery stays.
- Why simpler: adding an effect never needs another pane.
- Files: `src/ui/inspector.rs`, `src/ui/effects_ui.rs`, `src/ui/gallery_filter.rs`. Size: **M**

**94. An applied effect row is: on/off, name, drag handle.** Already the rule from simplify wave 1; audit every effect row and the
Mixer's filter rows for leftover inline buttons and move them to right-click, using `ui::list_rows`.
- Files: `src/ui/effects_ui.rs`, `src/ui/mixer_ui.rs`, `src/ui/list_rows.rs`. Size: **S**

**95. Multi-select edits the shared fields.** With several clips selected, the Inspector shows the fields they share; a change
applies to each, one undo step; fields that differ show "—". Today it focuses one clip.
- Files: `src/ui/inspector.rs`, `src/ui/app/edit_ops.rs`. Size: **L**

## J. Windows and dialogs (changes 96-100)

**96. Fewer floating windows: small tasks become popovers next to the button.** Go to (timecode), Set Value, Set Keyframe,
Set Text Style, Find, Paste Attributes and Import URL open as anchored popovers (an `egui::Area` under the control that
opened them), close on Esc or a click outside, and never stack. 7 windows stop being windows.
- Why simpler: no window juggling; the answer appears where you asked.
- Files: `src/ui/find_ui.rs`, `src/ui/paste_ui.rs`, the Go to / Set Value / Set Keyframe / Set Text Style call sites, `src/ui/menu.rs` (a shared `popover` helper). Size: **M**

**97. Tools that make a file become a page row, not a window.** Compress, Convert To…, Burn to Disc and Tone Generator move into
the Export page as rows under "More outputs ▸", with their current bodies. Their Actions keep opening them (now on the Export page).
- Files: the four windows' drawers, `src/ui/export_ui.rs`, `src/ui/app/layout_ctl.rs`. Size: **M**

**98. One window at a time, centred on what opened it.** When a second non-modal window opens, the first one minimises to a chip in
the status line (change 51) instead of staying on top. Click the chip to bring it back.
- Files: `src/ui/app/windows.rs`, `src/ui/status_bar.rs`. Size: **M**

**99. What's New is a toast, not a window.** On the first start of a new version: "Updated to 1.4.0 · What's new". The window
(`app/whatsnew.rs`) opens only from the toast or Help.
- Files: `src/ui/app/whatsnew.rs`. Size: **S**

**100. Every window has the same footer.** Primary button on the right, Cancel left of it, Esc = Cancel, Enter = primary. Audit the
44 call sites against one `ui::dialog_footer` helper.
- Files: `src/ui/mod.rs` (new helper), every `egui::Window::new` call site. Size: **M**

## K. Export, Color and Audio pages (changes 101-106)

**101. Export page: one decision, then Export.** The top of the Export pane is a single row of destination tiles (YouTube, TikTok,
Instagram, File, Audio only) and one big Export button with the file name and size estimate under it. Format, quality, range,
audio tracks and the 13 checkboxes move under one "Settings" fold, closed by default, which remembers it was opened.
- Why simpler: most exports are "same as last time" or "for this site".
- Files: `src/ui/export_ui.rs` (2,163 lines; split the body so the tile row and the fold are separate fns), `src/ui/app/quick_export.rs`. Size: **M**

**102. Export range follows what the user did.** With In/Out set, Export offers "In→Out" first; with clips selected, "Selection"; else
the whole edit. The choice is a three-way switch beside the button, not a field deep in settings.
- Files: `src/ui/export_ui.rs`. Size: **S**

**103. After export: Open, Show in folder, Export again.** The finished state of Export Progress shows those three buttons and the
file size and length. Today the last file is shown; make it the end of the flow.
- Files: `src/ui/app/render_pane.rs`. Size: **S**

**104. Color page: one wheel set, one click to compare.** The Color Wheels panel shows Lift / Gamma / Gain only (Offset and the
Primaries bars under More), and a "Before / After" toggle on the Preview's corner uses the existing wipe compare. Auto colour and
Colour match are buttons at the top of the Inspector's Color section.
- Files: `src/ui/color_ui.rs`, `src/ui/app/color_page.rs`, `src/ui/preview.rs` (wipe). Size: **M**

**105. Audio page: the four controls a beginner needs at the top of the Inspector.** Volume, Fade in, Fade out, and one "Clean up"
button that runs the one-click repair chain (exists from audio-dsp). Normalize, Match Loudness, Auto Duck, buses and filters sit
below it in a "More" fold.
- Files: `src/ui/inspector_audio.rs`, `src/ui/app/audio_actions.rs`. Size: **S**

**106. Mixer strips start minimal.** Name, fader, meter, mute, solo. Pan shows on hover; routing, mono and filters are on the strip's
right-click (the simplify rule), and a project with no buses shows one Master strip and "+ Add bus".
- Files: `src/ui/mixer_ui.rs`. Size: **S**

## L. Words, first run and consistency (changes 107-110)

**107. Bracket-aside sweep.** Labels lose their bracketed asides; the aside goes in the tooltip: "Pre-render" (was Movie Mode (pre-render)),
"Render Selection", "Render in Place", "Blur", "Mute" (in a Censor ▸ submenu), "Slow Motion", "Cut Tool", "Mask Tool", "Remove Unused" (the
count moves into the tooltip), "Split at Playhead" stays. A test fails on any `Action` label or `menu::row` literal containing "(" that
isn't a shortcut hint.
- Files: `src/hotkeys.rs`, `src/ui/timeline/menus.rs`, `src/ui/preview.rs`, `src/ui/library.rs`, a new test in `src/ui/menu.rs`. Size: **S**

**108. A sample project on the Home page.** One "Try a sample" card (built from the `--selftest` demo media generator, made on demand,
never shipped as files) so a first-timer can try cutting before importing anything.
- Files: `src/ui/home_page.rs`, `src/ui/app/home_ctl.rs`, `src/selftest.rs` (reuse its media builder). Size: **M**

**109. The welcome window shrinks to the format picker.** The first-run window today has three cards (ffmpeg status, twelve keys, a
starting format and an Explorer entry). Keep the format picker and the opt-in Explorer check; the keys move to the one-time hints (34)
and F1's Basics tab (38); ffmpeg status shows only when ffmpeg is missing, as a status-line warning with a "Fix" button.
- Files: `src/ui/onboarding.rs`, `src/ui/app/layout_ctl.rs`, `src/ui/status_bar.rs`. Size: **S**

**110. One size scale for every control.** Icon buttons 24 × 22, text buttons 22 tall, menu rows 24, list rows 24, the status line 22.
Collect the scattered constants into `theme.rs` (`Sizes`) so new panes inherit them, and raise anything smaller. Cozy/Sharp themes
keep their own corner radius.
- Files: `src/theme.rs`, `src/ui/tools.rs` (`icon_button`), `src/ui/menu.rs`, `src/ui/list_rows.rs`, `src/ui/titlebar.rs`. Size: **M**

### Before / after, part 2

| | Before | After |
|---|---|---|
| Viewer transport controls | about 15 | **6** |
| Viewer right-click rows | 14 checks plus rows | **8** first level |
| Library header controls | 5 | **3** (search, ⋯, Import) |
| Library right-click first level | 64 rows across the menus | **8 + More** (item), **4 + More** (empty) |
| Floating windows a user meets in normal editing | about 30 titles | **about 15** (7 become popovers, 4 move to the Export page, Speed / Retime to the Inspector, What's New to a toast, Import Report only on problems) |
| Export decisions before the button | format, quality, range, 13 checks | **1** (destination), Settings folded |
| First-run windows | Welcome (3 cards) + What's New | Welcome (format only) |

---

## M. The Alt radial menu (changes 111-120)

_Kash's idea, 2026-12-03: hold Alt and a circular menu opens at the pointer, organised as a tree (Selection,
Playback, Library / assets, Effects, Editing, Panels), so the thing you need is a flick away instead of a hunt
through menus and panels._

```
                         Select
                    ┌──────────────┐
           Panels  ╱   Select All   ╲  Playback
                  ╱  To End · Gap    ╲
                 │        ●          │      ← the pointer, where Alt was held
           Edit   ╲  (release here   ╱  Media
                   ╲   = cancel)    ╱
                    └──────────────┘
                         Effects

   Flick toward "Edit" ──► a second ring opens around it:
        Split · Ripple Delete · Delete, Leave Gap · Trim Start to Playhead ·
        Trim End to Playhead · Duplicate · Add Marker · Mark In / Out
```

**111. Hold Alt alone to open the radial menu at the pointer.** It opens after Alt has been held for 200 ms
with no other key and no mouse button. Releasing Alt over a slice runs it; releasing in the centre, or pressing
Esc, cancels. Any key or click during the hold makes it an ordinary Alt chord and the ring never appears, so
`Alt+1..6`, `Alt+X`, `Alt+S`, Alt+drag (slip / roll), Alt+click (single clip of a linked pair) and Alt+wheel all
keep working. A quick Alt tap does nothing (the custom title bar has no native menu for it to activate).
- Why simpler: one key reaches 48 common verbs and every panel, right where you are looking, no menu bar trip.
- Files: new `src/ui/radial.rs` (an `egui::Area` on the foreground layer, drawn only while open, so idle
  repaint stays at 0), `src/ui/app/mod.rs` (raw-input hook: track Alt press time and "something else happened"),
  `src/hotkeys.rs` (a `ShowRadial` Action for the palette and rebinding), `src/ui/app/tools_ui.rs` (its `ToolDef` row),
  an `assert_no_idle_repaint_radial` test.
- Size: **M**

**112. Six fixed slices: Select, Playback, Media, Effects, Edit, Panels.** Always in the same place (Select at the
top, then clockwise), so the hand learns directions and an expert can flick without reading. Each slice shows a
plain label and its icon; the tooltip and the shortcut text sit under the hovered item.
- Files: `src/ui/radial.rs`. Size: **S**

**113. A tree: each slice opens a second ring of up to 8 items.** Hovering (or flicking toward) a slice for 150 ms
opens its ring around it; moving back toward the centre goes up a level. Default rings:
- **Select:** Select All, Deselect, Select to End, Select to Start, Clips Under Playhead, Same Label, Zoom to Selection, Select Gap.
- **Playback:** Play / Pause, Play In→Out, Loop, Go to In, Go to Out, Previous Cut, Next Cut, Full Screen.
- **Media:** Import, Add to Timeline, Record Voice, Record Screen, Replace Clip, Reveal in Media, Find, Proxies.
- **Effects:** Add Effect (search), Add Transition, Speed, Text, Shape, Mask, Color ▸, Clean Up Audio.
- **Edit:** Split, Ripple Delete, Delete and Leave Gap, Trim Start to Playhead, Trim End to Playhead, Duplicate, Add Marker, Mark In / Out.
- **Panels:** the 8 common panels and More… (change 115).
- Files: `src/ui/radial.rs`, a `RADIAL_DEFAULT` table of `Action`s. Size: **S**

**114. Context fills, never moves.** Items that don't apply (Split with nothing under the playhead, Clean Up Audio on
a video-only selection) are greyed in their slot, never removed, so positions never shift. The Edit ring acts on what
is under the pointer when Alt was held (a clip, a gap, the ruler), the same target rule as the right-click menus.
- Why simpler: muscle memory holds; goals.md forbids things that jump around.
- Files: `src/ui/radial.rs`, `src/ui/menu.rs` (reuse the per-frame enabled snapshot). Size: **S**

**115. The Panels slice opens panels as toggles.** Each panel item is highlighted while that panel is open and a
second pick closes it (the panel-button rule, `titlebar::panel_toggle_button`). More… opens a third ring, or, past
8 items, the searchable panel list from change 27 at the pointer. A panel opened this way arrives as a tab in the
Media group (change 49), never as a new split.
- Files: `src/ui/radial.rs`, `src/ui/app/menus.rs` (`toggle_action`), `src/ui/layout.rs` (`reveal`). Size: **S**

**116. Flick mode for experts.** Holding Alt and moving the mouse past the ring's radius in one direction picks that
slice without waiting for it to draw (a marking menu); a two-segment flick picks a second-ring item. The ring then
flashes the picked item for 150 ms so the user sees what ran.
- Files: `src/ui/radial.rs` (stroke recognition: two straight segments, angle bins of 45° / 60°). Size: **M**

**117. Keys inside the ring.** While it is open, `1`-`6` pick a slice and `1`-`8` pick an item in the open ring, the
arrow keys move between items, Enter runs. So the ring also works from a trackpad or without aiming.
- Files: `src/ui/radial.rs`. Size: **S**

**118. Make it yours.** Settings ▸ Shortcuts ▸ Radial menu shows the six slices and their rings as aligned rows
(`ui::list_rows`, drag handles); drag any Action from the list beside it into a slot, rename the slice, or reset.
Stored in `Settings.radial`; a `.sedit-radial` export sits next to keymap export. Luau scripts and plugins can be
added to a slot like any Action (scripts already appear as palette rows).
- Why simpler: power users shape it once, beginners never need to.
- Files: `src/ui/settings_ui/hotkeys.rs`, `src/settings.rs` (`radial` field with `#[serde(default)]`), `src/ui/radial.rs`. Size: **M**

**119. The trigger is a choice.** Settings ▸ Shortcuts ▸ "Open the radial menu with": Alt (default), middle-mouse hold,
`Q` held (for left-hand-on-keyboard users; `Q` is Trim Start today, so this one is opt-in), or Off. The palette's
"Radial Menu" row always works.
- Files: `src/settings.rs`, `src/ui/app/mod.rs`, `src/ui/settings_ui/hotkeys.rs`. Size: **S**

**120. Teach it once.** The first time Alt is held alone, the ring opens with a one-line chip under it: "Release on an
item to run it". After the third use the chip is gone for good (`Settings.hints_seen`, change 34). F1's Basics tab
gets a small diagram of the six slices.
- Files: `src/ui/radial.rs`, `src/ui/onboarding.rs`, `src/ui/cheatsheet.rs`. Size: **S**

## N. Panels that show only what you need (changes 121-135)

_Also from Kash, 2026-12-03: Tracking, Markers, Planner, Moodboard, Voiceover and the audio panels have far too
much going on, and only part of it is used at any one time. They must get simpler while every feature stays
reachable._

**121. The rule for every panel.** Each panel has a **core view**: the one to three things you do every time you
open it, big and obvious. Everything else sits in one **More** fold at the bottom (or a ⋯ menu for verbs), closed by
default, remembered per panel. Any control inside More can be right-clicked ▸ "Show in main view" to pin it into the
core view for that user, and right-clicked again to send it back. Nothing reorders itself by usage; the user decides.
This is not a global Simple/Pro switch: each panel keeps its own depth one click away.
- Files: new `src/ui/core_view.rs` (`core(ui, …)` + `more(ui, id, …)` helpers and the pin list), `src/settings.rs`
  (`pinned_controls: BTreeMap<String, Vec<String>>`, `#[serde(default)]`), then each panel below.
- Size: **M**

**122. Voiceover: one big Record button.** Core view: the Record / Stop button (the largest control in the pane), the
live level meter beside it, and the current input's name as small text. Punch in at the playhead is on by default and
moves to More (it's what users expect: the take lands where you are). Input, Channels (Mono / Stereo) and Retake go
into More; Retake also appears as a button next to Record only right after a take. The takes list collapses to one line
"3 takes ▸" that expands in place.
- Why simpler: today's input, channels, punch-in, Record / Stop, Retake and takes become one button and a meter.
- Files: `src/ui/voiceover_ui.rs` (220 lines), `src/ui/app/voiceover_pane.rs`, `src/settings.rs` (punch-in default). Size: **S**

**123. Screen Recording: pick what, then Record.** Core view: a source picker (Screen / Window / App / Area) with its live
preview, a microphone on/off toggle, and Record. The 7 checkboxes, 7 sliders and audio-track list (Mix / System / Mic / App
tracks, Hide on Record, preview toggle, frame rate, quality) go into More with today's defaults.
- Files: `src/ui/capture_ui.rs` (1,083 lines), `src/ui/app/recorder_pane.rs`. Size: **M**

**124. One "Record" entry point for both.** Media ▸ Record (and the radial Media ring) offers Voice and Screen side by side;
both panes keep their own home, but the user never has to know which pane holds which.
- Files: `src/ui/app/menus.rs`, `src/ui/radial.rs`. Size: **S**

**125. Audio, overall: one place per job.**
- Volume, fades, Clean Up → the Inspector's Audio section (change 105).
- Levels and buses → the Mixer (change 106).
- Loudness → one LUFS meter on the Mixer's Master strip; the Audio Scopes' spectrum and goniometer go under Scopes ▸ Audio (change 46).
- Beats → Beat Aligner (change 126).
- Voice → Voiceover (change 122).
The Audio page shows the Mixer and the Inspector by default; the rest open from the radial Media / Effects rings or the Panels slice.
- Files: `src/ui/layout.rs` (`audio_layout`), `src/ui/mixer_ui.rs`, `src/ui/audio_scopes_ui.rs`. Size: **S**

**126. Beat Aligner: Detect, then Cut.** Core view: the song's waveform with its beat marks, a "Detect beats" button and a
"Cut to beats ▾" button (every beat / every bar / every section). Tapping, sections, continuous fill, the player row, and
the 5 dropdowns and 6 sliders go into More. Today the pane has 20 buttons.
- Files: `src/ui/beat_aligner.rs` (942 lines), `src/ui/app/beats_ctl.rs`. Size: **M**

**127. Mixer: compact strips first.** On top of change 106: a "Meters only" view (one thin meter per bus with its name),
which is the Mixer's default height on the Edit page; dragging the pane taller or clicking a strip shows full strips.
- Files: `src/ui/mixer_ui.rs` (1,297 lines). Size: **S**

**128. Captions: list, Transcribe, Add.** Core view: the cue list (time, text, aligned rows) with "Transcribe" and "+ Add" in
the header. Style (where most of the 18 sliders live) opens as a popover from a "Style" button, with presets first and the
sliders under its own More. Import / Export SRT / VTT, Burn in, To text clips and Clear all stay in ⋯.
- Files: `src/ui/subtitles_ui.rs` (1,441 lines), `src/ui/transcript_ui.rs`, `src/ui/app/transcript_pane.rs`. Size: **M**

**129. Tracking: "Track this" and done.** Core view: one "Track selected clip" button. It places a box at the clip's centre
on the Preview (drag to move or resize it before starting), tracks, and shows "Tracked · Attach a title / Attach a blur /
Attach a clip" buttons for the result path. Point vs area, the 3 sliders and the path list go into More.
- Why simpler: today the user picks a clip, places a box, chooses a mode and tunes sliders before anything happens.
- Files: `src/ui/tracking_ui.rs` (325 lines), `src/ui/preview.rs` (box handles), the tracking job glue. Size: **M**

**130. Markers: a list you can read.** Core view: one row per marker, colour dot, name (edit in place), time; click seeks
(already). Search sits in the header. The label filter, the 3 dropdowns, Import / Export, "Copy as list", snap / link to clip
go into ⋯ and the row right-click. Range markers show their length as a fixed right-aligned column.
- Files: `src/ui/markers_ui.rs` (1,234 lines). Size: **S**

**131. Planner: the to-do list only.** Core view: the Plan tab's rows (checkbox, title, done/total) and "+ Add task". Notes and
Timer become tabs that appear only after first use, or from ⋯ ▸ Notes / Timer. Labels, moodboards on tasks and the progress bar
go into the row right-click and More.
- Files: `src/ui/planner.rs` (1,074 lines). Size: **S**

**132. Moodboard: one grid, drop to add.** Core view: a thumbnail grid that accepts drops from the Media pane, Explorer and the
web snapshot tool, with a search box. List view, slideshow and tag editing go into ⋯ and the card right-click.
- Files: `src/ui/moodboard_ui.rs` (625 lines). Size: **S**

**133. The same pass for the rest.** Playlists (core: the list and Play), References (core: one search box), Device Preview
(core: a device picker over the video), Project Notes (core: the text), History (core: the list with a Restore button on
hover), Auto-cut (core: "Find silences" and "Cut them" with the threshold under More). One small PR per panel, using the
`core_view` helpers.
- Files: `src/ui/music_ui.rs`, `src/ui/reference_ui.rs`, `src/ui/emulator.rs`, `src/ui/styles_ui.rs`, `src/ui/history_ui.rs`, `src/ui/autocut_ui.rs`. Size: **M**

**134. A panel opens on its core view, even if More was open last time, when the panel is opened from the radial menu or a
contextual button.** Opening from its own tab keeps the remembered state. So a quick trip ("record a line") is always short.
- Files: `src/ui/core_view.rs`, `src/ui/layout.rs` (`reveal` passes the source). Size: **S**

**135. A test that keeps panels small.** For each pane drawn with default settings and no selection, count the interactive
widgets in its core view (an egui `Context` pass that counts `Response`s with `Sense::click`); fail above 12. New panes
inherit the budget, so the clutter doesn't creep back.
- Files: `src/ui/app/tests.rs`, `src/ui/core_view.rs`. Size: **M**

### Before / after, panels

| Panel | Controls visible today (rough, from the code) | Core view after |
|---|---|---|
| Voiceover | input, channels, meter, punch-in, Record / Stop, Retake, takes list | **Record, meter** (+ input name) |
| Screen Recording | source, preview, 7 checks, 7 sliders, 12 buttons, track list | **source, mic, Record** |
| Beat Aligner | 20 buttons, 5 dropdowns, 6 sliders | **Detect, Cut to beats** |
| Captions | header, Style section with 18 sliders, cue rows with inline buttons | **Transcribe, + Add, cue list** |
| Tracking | clip pick, box, mode, 3 sliders, path list | **Track selected clip** |
| Markers | filter, search, 3 dropdowns, list | **search, list** |
| Planner | 3 tabs, progress, 5 checks, list | **list, + Add task** |
| Moodboard | 3 views, tags, grid | **grid, search** |
| Mixer | strips with routing, pan, filters, 11 buttons | **meters** (full strips on demand) |

---

---

# Part 3: the assistant in the edit, the project laid bare, and a friendlier look (changes 136-192)

_Added 2026-12-03 from Kash's notes: the chat pane is fine for chatting but wrong for editing; edits should start
from what is selected, in a small bubble over the Preview. Context should go in as text, not screenshots, with
clips, areas and drawn annotations. Requests should be able to go to the Claude desktop app over MCP, so its sessions
do the work with the editor's tools. Training data should be easy to make and valid. There should be one place to see
the project's technical data and history. Jobs, Rendering and Performance should be one panel. Buttons should be
bigger, with less text and icons that look like real things, and the default look should be Frutiger Aero, with
gradients and glass blur._

### What exists today (so this builds on it, not beside it)

| Piece | Today | Where |
|---|---|---|
| Assistant pane | a full chat app: chats sidebar, message column, composer with attachments, capture menu (current frame, a panel, an area of the window, the timeline range), dictation, model / effort pickers, Tasks and Skills in ⋯ | `src/ui/assistant_ui.rs`, `src/ui/app/assistant_ctl.rs`, `src/ui/assistant_data.rs` |
| Backends | a CLI agent child process with the editor's MCP server, two other CLI agents, a custom command, and **"external"**: the request is queued for any MCP client that calls `assistant.wait` | `src/engine/agent.rs:1-16, 44`, `assistant_ctl.rs:391-398` |
| Assistant MCP tools | `assistant.send`, `.status`, `.stop`, `.add_selection`, `.capture`, `.attachments`, `.attachment`, `.wait` | `assistant_ctl.rs:1515-1640`, `tools_context.rs:663` |
| Context | `editor.context`, pinned chips (`AssistantAddSelection`), Project Context, comments as markers | `assistant_ctl.rs` `compose_context`, `model::context` |
| Missing | no tool for an external session to **reply into the editor**, no inline bubble, no point-at-it-as-text capture, no annotations, no training-data export, no one-click desktop connection |  |
| Jobs / Rendering / Performance | three panes (`Pane::Jobs`, `Pane::Rendering`, `Pane::Performance`) plus a top-bar indicator and a top-bar button | `src/ui/app/jobs_pane.rs`, `render_pane.rs`, `perf_ctl.rs`, `src/ui/perf_ui.rs` |
| Graphics | eframe with the `glow` (OpenGL) backend; 25 themes; Cozy / Sharp corners; icon overrides | `Cargo.toml:14`, `src/theme.rs`, `src/ui/settings_ui/appearance.rs` |

This part's constraint on vendor names: **no vendor names in assistant-facing text** (prompts, tool descriptions, skill
text). Settings labels the user reads may name the desktop app they connect to, because that's the thing they're picking.

## O. The assistant bubble: edit from the selection (changes 136-146)

```
 ┌──────────────────────────── PREVIEW ─────────────────────────────┐
 │                                                                  │
 │                    (the frame)                                   │
 │                                                                  │
 │      ╭───────────────────────────────────────────────────────╮   │
 │      │ ▣ 3 clips · V1 0:12–0:41   ✎ 1 note   ⬚ 1 area    ✕   │   │
 │      │ [ make these punchier, cut the pauses…              ]  │   │
 │      │  /tighten   /captions   /zoom-in   /match-color   ➤    │   │
 │      ╰───────────────────────────────────────────────────────╯   │
 │ 00:00:12:04        ⏮  ▶  ⏭                    Fit ▾   ⛶          │
 └──────────────────────────────────────────────────────────────────┘
     after Send:  ╭ ✓ Done · cut 4 pauses, 3 steps   [Undo] [Open chat] ╮
```

**136. A bubble over the Preview when you select something.** With the assistant on, selecting clips (or a range, a
marker, keyframes, a preview area) shows a small floating bubble at the Preview's lower edge: the context as chips, a
one-line prompt, up to four skill chips, and Send. It doesn't appear while playing, never takes keyboard focus until
clicked (Space, JKL and every key keep working), and fades to a small orb after 4 s untouched. The orb
expands it again; Esc closes it for this selection.
- Why simpler: "do this to these" starts where the user already is, with the context filled in.
- Files: new `src/ui/assistant_bubble.rs` (an `egui::Area` anchored to the Preview rect, drawn only when visible), `src/ui/app/preview_pane.rs`, `src/ui/app/assistant_ctl.rs` (reuse `compose_context`, `resolve_skill`, `enqueue`), an `assert_no_idle_repaint_assistant_bubble` test.
- Size: **M**

**137. On and off in one place.** Settings ▸ Assistant ▸ "Show the assistant bubble on selection" (on when an assistant
backend is set up, off otherwise), and the existing assistant toggle in the top bar hides the bubble too. The full
Assistant pane stays exactly as it is, for long chats.
- Files: `src/settings.rs` (`assistant_bubble: bool`, `#[serde(default)]`), `src/ui/settings_ui/assistant.rs`. Size: **S**

**138. Skill chips that fit the selection.** The bubble shows the four skills whose declared scope matches what is
selected (clips, audio, text, keyframes, a range), from the existing skills catalogue (`engine::skills`). Typing `/`
lists all of them with search. A chip runs immediately with the selection as its input, with no typing needed.
- Files: `src/engine/skills.rs` (a `scope` field in the skill header, default "any"), `src/ui/assistant_bubble.rs`. Size: **S**

**139. Results land in the bubble, one Undo for the whole thing.** A reply streams as one line ("Cutting pauses… 2 of 4"),
ends as "✓ Done · what changed · Undo · Open chat". The assistant's edits for one request are already grouped (`mcp-context`'s
undo groups). The Undo button undoes the group, and the chat keeps the full log.
- Files: `src/ui/assistant_bubble.rs`, `src/ui/app/assistant_ctl.rs`. Size: **S**

**140. Show what will change before big edits.** When a request touches more than 10 clips or deletes media from the timeline,
the bubble shows "Review: 14 clips, 2 deleted · Apply · Discard" with the affected clips outlined on the timeline (the
same paint as change 53) before anything is committed. The existing guard / permissions decide when it asks.
- Files: `src/ui/assistant_bubble.rs`, `src/ui/app/assistant_ctl.rs`, `src/mcp/perms.rs`, `src/ui/timeline/paint.rs`. Size: **M**

**141. Drag anything into the bubble.** Files from Explorer become attachments (exists for the pane; reuse it). Clips dragged
from the timeline, items from the Media pane, Gallery cards and markers become **context chips** (text, change 147). An image
on the clipboard pastes with Ctrl+V.
- Files: `src/ui/assistant_bubble.rs`, `src/ui/app/drops.rs`, `src/ui/DragPayload` handling in `src/ui/mod.rs`. Size: **S**

**142. A context tray, visible before sending.** One row of chips above the prompt (bubble and pane both): each chip says what it
is ("3 clips", "Area on frame 0:12", "Note: 'too dark'", "Keyframes · Scale · 4"), hovering shows the exact text the assistant
will get, ✕ removes it, and a small size estimate shows on the right. Nothing hidden rides along.
- Why simpler: you know exactly what the assistant knows.
- Files: `src/ui/assistant_ui.rs` (composer), `src/ui/assistant_bubble.rs`, `src/ui/app/assistant_ctl.rs`. Size: **S**

**143. "Ask about this" on every right-click.** The clip, gap, ruler, marker, keyframe and Media-item menus get one first-level
row, "Ask the assistant…", that opens the bubble with that thing as context. It shows only while the assistant is on.
- Files: `src/ui/timeline/menus.rs`, `src/ui/library.rs`, `src/ui/timeline/mod.rs`, `src/hotkeys.rs` (`AssistantAddSelection` exists; add `AskAssistant`). Size: **S**

**144. The radial menu's centre opens the assistant.** The rings stay at 8 items, so the assistant takes the centre: hold Alt,
click the centre, and the bubble opens with the selection. Releasing in the centre without a click still cancels.
- Files: `src/ui/radial.rs`. Size: **S**

**145. Voice in the bubble.** The microphone button from the pane (dictation, Push to Talk) sits in the bubble too, so "tighten
these up" can be said with clips selected.
- Files: `src/ui/assistant_bubble.rs`, `src/ui/app/voice_ctl.rs`. Size: **S**

**146. The bubble remembers the last three requests per kind of selection** (an up-arrow in the prompt recalls them), so
repeated edits ("same for these") are one key.
- Files: `src/ui/assistant_data.rs`. Size: **S**

## P. Point at it: context as text, not screenshots (changes 147-156)

**147. Every chip is text the assistant can act on.** A clip chip carries id, name, track, start / end, source in / out,
speed, effects with their parameters, keyframes and linked clips, in the same compact form as `editor.context`. An area chip
carries the frame time, the rectangle or polygon in canvas pixels and as 0-1 fractions, and the layers under it with their ids
and bounds. Screenshots are an optional extra, never the only thing.
- Why simpler: the assistant can address exactly what you meant by id, so the edit is right the first time.
- Files: `src/model/context.rs`, `src/ui/app/assistant_ctl.rs` (`compose_context`), `src/ui/app/tools_context.rs`. Size: **M**

**148. A Point tool for the timeline: box or polygon.** A new tool (`Tool::Point`, from the bubble's ⬚ button and the radial Select ring; no default key, because `.` and `,` nudge clips, but it is rebindable) draws a
box with a drag, or a polygon with clicks (double-click closes it), over the lanes. Whatever it encloses, clips, parts of clips
(as time ranges), keyframes, markers, transitions, becomes one context chip. It does not change the edit selection, so pointing
never breaks what you had selected.
- Files: `src/ui/tools.rs` (Tool variant, frozen-enum note in the PR), `src/ui/timeline/mod.rs`, `src/ui/timeline/arm.rs` (a `LegacyTool` row; test), `src/hotkeys.rs` (`ToolPoint`, unbound), a `ToolDef` row.
- Size: **M**

**149. The same tool on the Preview: areas of the frame.** On the Preview, Point draws a box, a polygon or a freehand lasso. The chip
says what is there as text (change 147). Holding Shift adds a cropped picture of the area as an attachment too, for things only
pixels can show (a face, a colour cast).
- Files: `src/ui/preview.rs`, `src/ui/app/preview_pane.rs`, `src/ui/app/assistant_ctl.rs` (`assistant.capture` gets a `region` arg). Size: **M**

**150. Annotate the frame, then send the annotation.** An Annotate mode on the Preview (the bubble's ✎ button or the radial Effects ring; unbound by default):
arrows, circles, boxes, freehand and short text notes in a bright overlay that is not part of the project. "Add to chat" sends
it as text (each mark: kind, points, its note, the time, the layers under it) plus one picture of the frame with the marks drawn.
"Keep as note" saves it as a marker with the drawing, so it shows again at that time (comments already are markers).
- Why simpler: "make this bigger, move that here" becomes a drawing, which is how people already brief editors.
- Files: new `src/ui/annotate.rs`, `src/ui/preview.rs`, `src/model` (marker `drawing: Vec<Mark>`, `#[serde(default)]`), `src/ui/app/assistant_ctl.rs`. Size: **L**

**151. Draw a motion path for animation.** In Annotate, a "Path" mark drawn over the frame (with optional speed: drawn faster = moves
faster) attaches as a point list with times. "Move the title along this path" then has exact numbers. The Animator's existing path
and keyframe-block tools are the target, so the result is editable keys, never a baked render (goals.md's co-pilot rule).
- Files: `src/ui/annotate.rs`, `src/ui/animator.rs` (read side), `src/model/context.rs`. Size: **M**

**152. Point at keyframes and curves.** In the Animator and the Inspector, a box or Shift+click over keyframes makes a "Keyframes"
chip: property, times, values, easing, and the clip. "Smooth these out", "make it overshoot" then acts on exactly those keys.
- Files: `src/ui/animator.rs`, `src/ui/mod.rs` (keyframe widget), `src/model/context.rs`. Size: **S**

**153. A range is one drag.** The ruler drag from change 9 offers "Ask about this range" on release (a small chip under the
ruler) while the assistant is on.
- Files: `src/ui/timeline/mod.rs`, `src/ui/assistant_bubble.rs`. Size: **S**

**154. Words from the transcript.** Selecting words in the Captions ▸ Words tab adds a chip with the words, their times and their
clip ("cut from 'so basically' to 'anyway'").
- Files: `src/ui/transcript_ui.rs`, `src/model/context.rs`. Size: **S**

**155. Chips survive in the chat.** Sent context chips stay in the message as clickable chips: clicking one re-selects those clips or
jumps to that time and frame. So the chat history stays tied to the edit.
- Files: `src/ui/assistant_ui.rs`, `src/ui/assistant_data.rs` (store chip refs, not just text). Size: **S**

**156. MCP tools for all of it.** `assistant.context_add {kind, ids|range|region|marks}`, `assistant.context_list`,
`assistant.context_clear` and `preview.annotations`, so an external session can read exactly what the user pointed at, and a
script can build context too. Each gets a `ToolDef` row (parity tests).
- Files: `src/ui/app/assistant_ctl.rs`, `src/ui/app/tools_context.rs`. Size: **S**

## Q. Send it to the Claude desktop app over MCP (changes 157-163)

```
  Simple Editor                                   Claude desktop app
  ┌─────────────────────┐   local MCP server     ┌───────────────────────────┐
  │ bubble / chat  ──►  │  assistant.wait  ◄──── │ session A (looping wait)  │
  │ queue (+context)    │  assistant.reply ────► │   uses timeline.*, clip.* │
  │ shows replies  ◄──  │  every editor tool ◄── │ session B …               │
  └─────────────────────┘                        └───────────────────────────┘
```

**157. "Send to: Desktop app" is a first-class choice.** Settings ▸ Assistant ▸ Send requests to: Built-in agent / Desktop app /
Custom command. "Desktop app" is today's "external" backend under a plain name. The bubble and the pane show where a request
went ("Sent to Desktop · session A").
- Files: `src/ui/settings_ui/assistant.rs`, `src/ui/app/assistant_ctl.rs`, `src/engine/agent.rs` (labels only). Size: **S**

**158. Connect in one click.** A "Connect the desktop app" button adds the editor's MCP server to the desktop app's MCP config. It shows
the exact entry first and backs up the file before writing. The entry runs `simple-editor.exe --mcp-stdio`, a tiny stdio-to-HTTP
bridge to the running editor's local MCP server (std I/O plus a localhost `TcpStream`, no new crate), so desktop apps that only
start stdio servers work too. A "Disconnect" button removes the entry. It never touches any other server in that file.
- Files: `src/main.rs` (`--mcp-stdio` flag), new `src/mcp/stdio_bridge.rs`, `src/ui/settings_ui/assistant.rs`, `src/mcp/mod.rs` (port discovery file in `%LOCALAPPDATA%`). Size: **M**

**159. Replies come back into the editor.** A new tool, `assistant.reply {text, progress?, done?}`, posts a session's answer and progress
into the bubble and the chat. `assistant.ask {question, options[]}` puts buttons in the bubble and returns the user's pick. Today a desktop
session can read requests (`assistant.wait`) but has no way to answer inside the editor.
- Files: `src/ui/app/assistant_ctl.rs` (two `ToolDef`s, `ToolKind::Ui` / `Job`), `src/ui/assistant_bubble.rs`, `src/ui/assistant_ui.rs`. Size: **S**

**160. A ready-made "link" prompt for the desktop side.** The MCP server offers one prompt (`prompts/list`): "Work with Simple Editor",
which tells the session to loop `assistant.wait`, act with the editor's tools, and answer with `assistant.reply`. In the desktop app
it's one pick from the prompt menu; no copying instructions. The prompt text carries no vendor names.
- Files: `src/mcp/mod.rs` (`prompts/list`, `prompts/get`), `src/mcp/tools.rs`. Size: **S**

**161. Several sessions, one per job.** Each `assistant.wait` call may carry a `session` name ("color", "captions"). The bubble's Send
button gets a small ▾ listing the sessions that are listening right now, so a request can go to the one already working on that part.
Unaddressed requests go to the longest-waiting session.
- Files: `src/ui/app/tools_context.rs` (`assistant.wait` arg), `src/ui/app/assistant_ctl.rs` (a per-session queue), `src/ui/assistant_bubble.rs`. Size: **M**

**162. You can see the link.** The status line (change 51) shows "Desktop · 2 listening" when sessions are waiting, "Desktop · not
listening" when none, which is a button that opens the connect help. If nothing picks a request up within 10 s, the bubble offers
"Copy request" (the prompt and its context as text) as a fallback.
- Files: `src/ui/status_bar.rs`, `src/ui/assistant_bubble.rs`. Size: **S**

**163. Permissions stay where they are.** Requests sent through the desktop app still pass the editor's MCP permission guard
(`src/mcp/perms.rs`); the bubble's "An agent asks for access" prompt is reused, inline, instead of a separate window.
- Files: `src/mcp/perms.rs`, `src/ui/assistant_bubble.rs`. Size: **S**

## R. Training data that is easy and valid (changes 164-167)

**164. Rate a result in one click.** Every finished request (bubble and pane) has 👍 / 👎. 👎 asks one optional line ("what was wrong")
and offers "Show me": do the edit yourself, then press Done.
- Files: `src/ui/assistant_bubble.rs`, `src/ui/assistant_ui.rs`, `src/ui/assistant_data.rs`. Size: **S**

**165. Teach by doing.** "Show me" (and a Record button in the bubble's ⋯) records the user's own edit as the tool calls that would
make it. Every Action already maps to a `ToolDef` row (`every_edit_op_has_a_tool`), so a manual edit can be written as tool calls,
paired with the request text and the context chips.
- Files: new `src/ui/app/teach.rs` (hooks the Action dispatch and the edit ops' undo labels), `src/ui/app/actions.rs`, `src/ui/app/tools_registry_tests.rs`. Size: **L**

**166. Only valid examples are saved.** Before an example is stored, the app replays its tool calls on a headless copy of the "before"
project and checks the result matches the "after" project (the same model code, no UI). Examples that don't replay are kept aside as
"needs fixing", never mixed in.
- Files: `src/ui/app/teach.rs`, `src/model` (project diff helper), `src/selftest.rs` (headless runner pattern). Size: **M**

**167. Export, locally, on purpose.** Settings ▸ Assistant ▸ Training data: on / off (off by default), the count of examples, Export
JSONL (request, context text, tool calls, before / after summary, rating, note), and "Leave out file paths" (on by default). Nothing is
sent anywhere; the file is written where the user picks.
- Files: `src/ui/settings_ui/assistant.rs`, `src/ui/app/teach.rs`, `src/settings.rs`. Size: **S**

## S. Project Data: see what the project relies on (changes 168-173)

**168. One "Project Data" panel with tabs: Overview, Media, History, Files, System.** It's an advanced panel (radial Panels ring,
View ▸ Panels ▸ More, and the status line's project name opens it). Each tab is a set of aligned rows (`ui::list_rows`) with a Jump,
Reveal or Fix button where there is one.
- Files: new `src/ui/project_data_ui.rs`, `src/ui/app/project_data_pane.rs`, `src/ui/layout.rs` (`Pane::ProjectData`, `ALL`, title), `src/ui/app/panes.rs`, an idle-repaint test, a `ToolDef` row.
- Size: **M**

**169. Overview: the project as a map.** Sequences, then tracks, then clips, then the media each uses, drawn as a small read-only node
map (the node editor's drawing code, `ui/nodes.rs`), with counts and total length. Clicking a node selects that thing in the edit.
- Files: `src/ui/project_data_ui.rs`, `src/ui/nodes.rs` (reuse the painter). Size: **M**

**170. Media: every file the project depends on.** One row per source: name, where it is, size, codec / resolution / frame rate, online
or offline, proxy state (queued / building N % / ready, exists), cache use, and "used in N clips". Offline files have Relink right there
(exists in the Library).
- Files: `src/ui/project_data_ui.rs`, `src/media/footage.rs` (read only), `src/ui/library.rs` (relink entry point). Size: **S**

**171. History: what happened and when.** The undo stack (exists, `history_ui.rs`) on a time strip together with saves, autosaves,
crash recoveries, imports, exports and assistant requests (each with its undo group). Restore works from any point, as today.
- Files: `src/ui/project_data_ui.rs`, `src/ui/history_ui.rs` (reuse rows), `src/ui/app/autosave.rs`, `src/ui/app/recovery.rs`. Size: **M**

**172. Files: everything else it needs.** Fonts, LUTs, shaders, Lottie / HTML layers, scripts, plugins, library items and templates
the project uses, each with "found" / "missing" and where it comes from. Before sharing a project, this is the checklist.
- Files: `src/ui/project_data_ui.rs`, `src/model` (a `dependencies()` walk), `src/engine/library.rs`, `src/engine/plugins`. Size: **M**

**173. System, and an export.** ffmpeg version and path, decoder in use (hardware / software), GPU, cache size and location, proxies
folder, and the settings the project depends on. "Copy report" puts all five tabs into Markdown on the clipboard; the assistant can read
the same report through `project.report` (new `ToolDef`).
- Files: `src/ui/project_data_ui.rs`, `src/ui/app/tools_project.rs`. Size: **S**

## T. One Activity panel: Jobs + Rendering + Performance (changes 174-176)

_This supersedes the popover-only plan in changes 28 and 47: the popover stays as a quick summary, and its "Show all" opens this one
panel._

**174. Merge the three panes into "Activity".** Top: whatever is running now (an export, proxies, a transcription) with a big
progress bar, ETA, Cancel. Middle: the queue (aligned rows, drag handles to reorder, exists in Jobs). Bottom: finished items with Open
and Show in folder (from Rendering, change 103). A slim playback strip (dropped frames, cache, UI frame time) sits at the very bottom
and expands into today's donut and tiles. `Pane::Jobs`, `Pane::Rendering` and `Pane::Performance` stay as serde names and all open
Activity (the way the Gallery absorbed Effects and Transitions).
- Why simpler: "is it done, is it smooth" has one answer in one place.
- Files: `src/ui/app/jobs_pane.rs`, `src/ui/app/render_pane.rs`, `src/ui/app/perf_ctl.rs`, `src/ui/perf_ui.rs`, `src/ui/layout.rs` (`#[serde(alias)]`, `drop_retired`), `src/ui/app/panes.rs`. Size: **M**

**175. One top-bar button for it.** The Jobs indicator and the Performance button become the single Activity toggle from change 28
(highlighted while open, a ring around it while something runs, a dot when something finished unseen).
- Files: `src/ui/app/menus.rs`, `src/ui/app/jobs_pane.rs`, `src/ui/app/perf_ctl.rs`. Size: **S**

**176. The Export page uses Activity.** The Export page's right column becomes Activity, so starting an export and watching it are
side by side.
- Files: `src/ui/layout.rs` (`export_layout`). Size: **S**

## U. Bigger, clearer, fewer words (changes 177-184)

**177. A size setting, Large by default for new users.** Settings ▸ Appearance ▸ Size: Normal / Large / Extra large (egui
`pixels_per_point` × 1.0 / 1.15 / 1.3, on top of Windows scaling). Existing users keep Normal.
- Files: `src/settings.rs` (`ui_size`), `src/ui/settings_ui/appearance.rs`, `src/ui/app/boot.rs`. Size: **S**

**178. Minimum hit targets: 28 pt for any button, 36 pt for transport, 44 pt for Play and Record.** Raise the size scale from change
110 to these numbers. A test walks each pane's core view (the counter from change 135) and fails on any clickable smaller than 28 × 28.
- Files: `src/theme.rs` (`Sizes`), `src/ui/tools.rs` (`icon_button`), `src/ui/media_bar.rs`, `src/ui/voiceover_ui.rs`, `src/ui/app/tests.rs`. Size: **M**

**179. Icon buttons that look like real things.** Common buttons get icons drawn as small objects, not line glyphs: a red record dot
with a highlight, a film strip, a pair of scissors, a speaker, a magnet, a folder, a gear, a play triangle on a glossy disc. They are
drawn by the painter on a gradient tile with a top highlight and a soft shadow (0 bytes of image data, works with every theme's colours).
The plain icon font stays for dense places (menus, list rows).
- Files: `src/ui/tools.rs` (Glyph drawing: a `glossy_tile` painter around `draw_glyph`), `src/theme.rs`. Size: **M**

**180. Optional full-colour icon set.** A 40-icon colour set at 2× as one PNG atlas, offered as a library download (like the whisper
models), so it costs nothing in the exe; installing it fills the existing icon-override slots (Settings ▸ Appearance ▸ Icons). If it
should ship inside the exe instead, that is about 120-180 KB: a size decision for the maintainer.
- Files: `library/` (the atlas and a manifest), `src/ui/settings_ui/appearance.rs`, `src/ui/layout.rs` (`pane_icon` overrides). Size: **M**

**181. Icons first, words in tooltips, on toolbars only.** Toolbars (timeline, viewer rail, transport, Media header) show icons with
the name in the tooltip. Menus, panel titles and settings keep their plain-name labels (the existing label rule). Where an icon is
ambiguous, a 2-3 letter caption sits under it at Large size.
- Files: `src/ui/app/timeline_pane.rs`, `src/ui/media_bar.rs`, `src/ui/library.rs`, `src/ui/tools.rs`. Size: **S**

**182. Cut secondary text.** Rows drop their second grey line unless it is the thing you came for (a duration, a status). Counts move into
chips. Explanatory sentences inside panes become a tooltip on an ⓘ. A grep-based test lists panes whose core view draws more than 40 words.
- Files: the panes touched in section N, `src/ui/app/tests.rs`. Size: **M**

**183. Bigger timeline by default.** Track height 64 pt for video and 48 pt for audio in new projects (thumbnails and waveforms you can read),
the 28 pt ruler from change 22, 10 pt trim handles from change 15.
- Files: `src/model` (default `Track.height`), `src/ui/timeline/mod.rs`. Size: **S**

**184. Clear states everywhere.** Every toggle shows on/off with fill colour and its icon changes (magnet on / off), not only an outline;
disabled controls show why in their tooltip (`on_disabled_hover_text`, used in a few places today, everywhere after).
- Files: `src/ui/tools.rs` (`icon_button`), `src/ui/titlebar.rs` (`toggle_fill`), the call sites without a disabled tooltip. Size: **S**

## V. Frutiger Aero by default, with glass (changes 185-192)

```
 ╭──────────────────────────────────────────────────────────────────────────╮  ← window: OS acrylic behind the title bar
 │ ◉ File Edit Clip View Help      ( Edit )  Color  Audio  Export     ◌ ⇪   │
 │ ╭──────────────╮ ╭──────────────────────────────────╮ ╭──────────────╮   │  ← frosted panels over a soft
 │ │ Media   ░░░░ │ │                                  │ │ Inspector ░░ │   │    sky-to-aqua gradient wallpaper
 │ │ ◍ Interview  │ │            PREVIEW               │ │ ▾ Transform  │   │
 │ │ ◍ B-roll     │ │                                  │ │   ◖ glossy ◗ │   │  ← glossy pill buttons with a
 │ ╰──────────────╯ ╰──────────────────────────────────╯ ╰──────────────╯   │    top highlight
 │ ╭──────────────────────────────────────────────────────────────────────╮ │
 │ │ ▬▬▬ clips with rounded, softly lit bodies ▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬▬   │ │
 │ ╰──────────────────────────────────────────────────────────────────────╯ │
 ╰──────────────────────────────────────────────────────────────────────────╯
```

**185. A new built-in theme, "Aero", as the default for new users.** Sky blue to aqua gradients, white frosted panels, glossy pill
buttons (vertical gradient, a bright top highlight, a soft inner shadow), 10 pt corners, soft drop shadows, green / aqua accents, a light
nature-feel gradient wallpaper behind the panels. "Aero Night" is its dark twin. The 25 existing themes stay, and current users keep
the theme they have.
- Files: `src/theme.rs` (new fields with `#[serde(default)]`: gradient stops, gloss strength, shadow, glass amount, wallpaper), `src/theme_import.rs` (`.sedit-theme` round-trip), `src/settings.rs` (default for new installs only).
- Size: **M**

**186. Gradients and gloss through one painter helper.** `theme::fill_rect(painter, rect, role)` paints a flat fill for flat themes and a
gradient + highlight for Aero, using egui meshes (vertex colours; egui 0.33 has no gradient brush, a 4-vertex mesh does it). Buttons, tabs,
clips, the status line and the bubble all go through it, so every theme stays one switch.
- Files: `src/theme.rs`, `src/ui/tools.rs`, `src/ui/titlebar.rs`, `src/ui/layout.rs` (tab paint), `src/ui/timeline/paint.rs`. Size: **M**

**187. Glass for panels that cost nothing at playback.** Panel backgrounds are frosted by blurring the **wallpaper**, not the live UI: the
wallpaper gradient is rendered once at low resolution, blurred once on the GPU (a small glow shader in a paint callback) and cached as a
texture; panels sample it under a white tint. It's redone only on resize or theme change, so there is no per-frame cost and no repaint
while idle.
- Files: `src/ui/glass.rs` (new: glow paint callback, a two-pass box blur, the cached texture), `src/theme.rs`, `src/graphics.rs` (compatibility mode falls back to a flat tint). Size: **M**

**188. Live glass only for floating things, and never while playing.** The bubble, the radial menu, popovers and toasts blur what is behind
them (a framebuffer copy of their rect, downsampled 4× and blurred) while paused. During playback they fall back to the cached wallpaper glass
plus a stronger tint, so the Preview never waits on a blur (playback must never stutter). The perf gate runs with a bubble open over the Preview.
- Files: `src/ui/glass.rs`, `src/ui/assistant_bubble.rs`, `src/ui/radial.rs`, `src/ui/menu.rs` (popover), `scripts/perf-bench.ps1` (a bubble-open scenario). Size: **L**

**189. The window itself uses the OS backdrop.** On Windows 11 the title bar area uses the system acrylic / Mica backdrop
(`DwmSetWindowAttribute` with `DWMWA_SYSTEMBACKDROP_TYPE`, through the `windows` crate already in use); on Windows 10 it falls back to the
gradient. 0 bytes, and it matches the desktop around it.
- Files: `src/ui/titlebar.rs` (`frame_style`), `src/main.rs` (transparent clear colour only for the title bar region). Size: **M**

**190. Readability guard.** A theme test checks every Aero text / background pair for at least 4.5:1 contrast (3:1 for large text), with
the tint over the lightest wallpaper point. Glass never sits behind the timeline lanes or the Preview picture.
- Files: `src/theme.rs` tests. Size: **S**

**191. One switch to calm it down.** Settings ▸ Appearance ▸ Effects: Full (gradients, gloss, glass) / Light (gradients, no blur) / Flat.
Compatibility graphics mode forces Flat. Low-power laptops on battery can opt into Light automatically.
- Files: `src/settings.rs`, `src/ui/settings_ui/appearance.rs`, `src/ui/glass.rs`. Size: **S**

**192. Motion that helps, briefly.** 120-160 ms ease-out on panels opening, the bubble appearing, the radial ring and tab switches (egui
`animate_bool_with_time`), all requesting repaints only while they run, and off when Windows' "Show animations" is off.
- Files: `src/ui/assistant_bubble.rs`, `src/ui/radial.rs`, `src/ui/layout.rs`, `src/ui/titlebar.rs`. Size: **S**

### Before / after, part 3

| | Before | After |
|---|---|---|
| Asking for an edit | open the Assistant pane, describe the clips in words, send | select, type in the bubble (or click a skill chip), send; context filled in as text |
| Pointing at things | capture menu screenshots | Point tool (timeline, preview), annotations, keyframe and word chips, all as text |
| Desktop app connection | external backend + `assistant.wait`, replies never come back | one-click Connect, a ready prompt, replies and questions in the bubble, several sessions |
| Training data | none | 👍 / 👎, teach by doing, replay-validated JSONL export (opt-in, local) |
| Seeing what the project relies on | Library badges, History pane, Performance ▸ Project | one Project Data panel: map, media, history, files, system, Copy report |
| Jobs / Rendering / Performance | 3 panes + 2 top-bar controls | **1 Activity panel**, 1 button |
| Smallest button | 22 pt and below in places | **28 pt** (36 transport, 44 Play / Record), Large size by default |
| Default look | flat themes | **Aero**: gradients, gloss, frosted glass, OS backdrop; Light and Flat one click away |

---

---

# Part 4: tools that come and go, a real file explorer, and lists that work (changes 193-262)

_Added 2026-12-03 from Kash's notes: Retake never gets used, and neither do a lot of features, because they're hard
to reach. A tool should be a button that shows up while you use it and goes away when you're done, with animation. The
Inspector should open when something is selected and not otherwise, and project settings belong somewhere of their own.
Tabs should be vertical on the right edge and slide in. The Library should feel like Windows Explorer, with less text,
proper alignment, nothing overflowing, big buttons and real coloured icons (a folder looks like a manila folder), and the
Media Browser merged in. Labels and markers are too hard and too inconsistent. The top bar and the right-click menus have
too many buttons that do the same thing, and Ctrl+P search doesn't find things because names are inconsistent. Then:
Tracking, Curves and the Inspector are very hard to use, and every list needs a rework: organised, with proper dropdowns,
less text, and text and dropdowns you can click._

### What the code shows

| Thing | Today | Where |
|---|---|---|
| Retake | a button in the Voiceover pane after a take; it deletes the last take's clips and records again | `src/ui/voiceover_ui.rs:129`, `src/ui/app/jobs.rs:137, 554` |
| Recording pill | exists: a small always-on-top pill with a stop hotkey, used for Hide on Record | `src/engine/rec_pill.rs` |
| Inspector with nothing selected | shows the project settings form | `src/ui/inspector.rs:437` |
| `M` (Add Marker) | a **clip marker** inside the clip when a selected clip is under the playhead, otherwise a ruler marker, so the same key does two different things | `src/ui/app/actions.rs:367-380` |
| Marker fields | time, duration, name, note, label, icon, sequence, done, author, plus separate clip markers, effect zones and comments-as-markers | `src/model/marker.rs:9-31` |
| Labels | a project-wide named colour list shared by clips, media, markers and Planner rows, edited in its own window | `src/model/marker.rs:62-67` |
| Command palette | `Ctrl+P` (falls back to `Ctrl+K`); a subsequence match over the label only, with no synonyms, no menu path, no typo tolerance | `src/hotkeys.rs:185, 542-546`, `src/ui/palette.rs:134` |
| Action labels with `…`, `(`, `/` or arrows | 82 | `src/hotkeys.rs` |
| Files using the shared list rows (`ui::list_rows`) | **14**; not the Library, Markers, Inspector, Effects, Mixer, Captions, History, Jobs, Planner, Gallery or Settings ▸ Hotkeys | `src/ui/list_rows.rs` |
| Curves | 2,189 lines: a property list with swatches and checkboxes on the left, a graph on the right, many key gestures (Ctrl+click, band, double-click to add, double-click a key for Set Value…) | `src/ui/curves.rs` |
| Tracking | pick a clip (or right-click ▸ Use selected clip), place a box, choose point or area, 3 sliders, a path list | `src/ui/tracking_ui.rs` |

## W. Tools that show up while you use them, then go (changes 193-201)

**193. Flyouts: a tool opens from its button, stays while you work, then leaves.** A flyout is a panel that slides out from
the button that opened it (150 ms), sits over the edge of the Preview or the timeline without moving any docked panel,
closes itself when the task it opened for finishes (a take is kept, a track finishes, a speed is applied) or when you click
elsewhere, and slides back. A pin keeps it open, and a second click on its button closes it (the toggle-highlight rule).
Flyouts never stack: opening one closes the last.
- Why simpler: features stop living in panels you have to open, arrange and close.
- Files: new `src/ui/flyout.rs` (anchored `egui::Area`, open / closing animation, "done" signal), `src/ui/titlebar.rs` (toggle styling), an `assert_no_idle_repaint_flyout` test.
- Size: **M**

**194. One Record button for voice and screen.** A red record button sits in the transport. Click it to record voice from the
playhead right away (input remembered). Click its small ▾ to choose Voice / Screen / Both. Recording shows the existing
recording pill (`rec_pill`: time, level meter, Stop) and the flyout with the full options only if you open it. The
Voiceover and Screen Recording panes stay for setup.
- Files: `src/ui/media_bar.rs`, `src/ui/app/voice_ctl.rs`, `src/ui/app/recorder_pane.rs`, `src/engine/rec_pill.rs`, `src/hotkeys.rs` (`RecordVoice`, rebindable). Size: **M**

**195. Takes instead of Retake.** Recording again over the same stretch doesn't need a Retake button: the new take goes on top as
the active take, and the earlier ones stay with that clip as alternates. The clip shows a small "Take 3 of 3 ◀ ▶" badge on
hover; ◀ ▶ swaps which take plays (one undo step), and right-click ▸ Takes ▸ lists them with a play button each. Unused takes
live in a "Takes" smart bin, never deleted unless you delete them.
- Why simpler: you just record again; nothing is thrown away by accident.
- Files: `src/model` (`Clip.takes: Vec<Id>` of alternate assets, `#[serde(default)]`), `src/ui/app/jobs.rs` (place the new take over the old one), `src/ui/timeline/paint.rs` (badge), `src/ui/timeline/menus.rs`, `src/ui/library.rs` (Takes smart bin). Size: **L**

**196. Restart a take while recording.** While recording, the pill has ↺ "Start over" (and a key, the Record key pressed again):
it throws the take in progress away and starts again from the same point, with the same pre-roll. That covers "I fluffed the
first line" without stopping.
- Files: `src/engine/rec_pill.rs`, `src/ui/app/jobs.rs`, `src/engine/capture.rs`. Size: **M**

**197. Count-in and pre-roll.** "3 · 2 · 1" on the pill before recording starts, and the timeline plays 2 s before the punch point
so you hear your cue. Both are on by default and switch off in the Record ▾ menu.
- Files: `src/engine/rec_pill.rs`, `src/ui/app/jobs.rs`, `src/playback.rs` (pre-roll seek only; no change to the audio path). Size: **S**

**198. Screen takes trim themselves.** A screen recording's last half-second (the click on Stop) and first second (the click on
Record) are trimmed off the placed clip, not the file, so you can extend the trim later. Screen takes stack like voice takes (195).
- Files: `src/ui/app/recorder_pane.rs`, `src/ui/app/jobs.rs`. Size: **S**

**199. After a take: a 4-second card, then gone.** "Take 2 · 0:14 · Keep · Again" appears where the pill was. Again = record over it
(a new take, 195). Doing nothing keeps it. The card fades out.
- Files: `src/ui/flyout.rs`, `src/ui/app/jobs.rs`. Size: **S**

**200. The same pattern for other hard-to-reach tools.** Speed (from the clip's speed badge or `Ctrl+R`), Auto-cut ("Find silences"),
Beat detection, Tracking (section AC), Remove Background and AI Upscale open as flyouts from the clip's right-click or the radial
menu, show their result, and close. Their panes stay for the deep settings.
- Files: `src/ui/retime.rs`, `src/ui/autocut_ui.rs`, `src/ui/beat_aligner.rs`, `src/ui/tracking_ui.rs`, `src/ui/flyout.rs`. Size: **M**

**201. Motion that tells you where things went.** Flyouts slide from their button and back into it; a dismissed card shrinks toward the
status line; a panel docking or closing animates its size. 120-180 ms, off when Windows animations are off (same rule as change 192).
- Files: `src/ui/flyout.rs`, `src/ui/layout.rs`. Size: **S**

## X. An Inspector that shows up for a selection, and project settings of their own (changes 202-208)

**202. The Inspector opens when something is selected and gets out of the way when nothing is.** Settings ▸ General ▸ "Inspector":
Auto (default) / Always / Manual. In Auto, selecting a clip, transition, marker or keyframes slides the Inspector in on the right
as an overlay; clearing the selection slides it out, and the Preview keeps its size, so no docked panel ever moves (goals.md's
"panels that jump" rule). Pinning it docks it as today.
- Files: `src/ui/layout.rs` (an overlay mode for `Pane::Inspector`), `src/ui/app/mod.rs` (selection-changed hook; `selection_changed` already fires), `src/settings.rs`, `src/ui/inspector.rs`. Size: **M**

**203. Project Settings becomes its own place.** File ▸ Project Settings… (and a click on the project name in the status line or title)
opens a Project Settings flyout: Name, Format, Size, Frame rate, Background, Max length, with More for the rest. The Inspector stops
showing it when nothing is selected (`inspector.rs:437`'s form moves, unchanged, into the flyout). Supersedes the project card in change 47.
- Files: `src/ui/inspector.rs` (move the form out), new `src/ui/project_settings_ui.rs`, `src/ui/app/menus.rs`, `src/hotkeys.rs` (`ProjectSettings`, `Ctrl+Alt+P` if free). Size: **S**

**204. A vertical tab rail on the right edge.** A slim rail of icon tabs with vertical names runs down the right side: Inspector,
Gallery, Captions, Mixer, Assistant, Activity, Project Data, and any panel the user drags onto it. Clicking a tab slides that panel
in over the right edge (the overlay from 202); clicking it again, or another tab, slides it away. The active tab is highlighted.
- Why simpler: one fixed place on screen for every side panel, and the Preview gets the room back when none is open.
- Files: new `src/ui/side_rail.rs`, `src/ui/layout.rs` (rail-hosted panes vs docked panes), `src/settings.rs` (`rail: Vec<Pane>`). Size: **L**

**205. Rail tabs move like tabs.** Drag a rail tab to reorder it, drag it into the docked layout to dock it, drag a docked tab onto the
rail to put it there. Right-click a rail tab: Pin open, Dock, Remove from rail.
- Files: `src/ui/side_rail.rs`, `src/ui/layout.rs` (tab drag targets). Size: **M**

**206. A left rail for the Media side, off by default.** The same rail on the left for Media, Gallery and Captions, for people who want
the whole width for Preview and Timeline. Settings ▸ Appearance ▸ "Side panels": Docked / Rails.
- Files: `src/ui/side_rail.rs`, `src/settings.rs`. Size: **S**

**207. Selection glows the rail, it doesn't open other panels.** Following the selection highlights the right rail tab (the existing
glow, `GLOW_SECS`) instead of opening it, except the Inspector in Auto mode (202).
- Files: `src/ui/side_rail.rs`, `src/ui/layout.rs` (`Surfaced`). Size: **S**

**208. The new Edit default with the rail.** The mock-up from change 39 keeps Media, Preview and Timeline docked; the Inspector moves
to the rail in Auto mode, so with nothing selected the Preview runs to the rail.
- Files: `src/ui/layout.rs` (`default_layout`). Size: **S**

## Y. The Media pane as a Windows-style file explorer (changes 209-219)

```
 ┌ ◀  ▶  ▲ │ ▸ This project ▸ Footage ▸ Day 1                       [🔍 Search Footage ] ┐
 ├──────────────────────┬──────────────────────────────────────────────────────────────┤
 │ ★ Quick access       │  [＋ Import]  [📁 New folder]        [▦ Icons ▾]  [⇅ Sort ▾] │
 │ 🎬 This project      │ ─────────────────────────────────────────────────────────────│
 │   📁 Footage         │  Name                         Duration      Size    Date     │
 │     📁 Day 1         │  🎞 Interview_A                  0:41     812 MB  12 Nov    │
 │   📁 Music           │  🎞 Interview_B                  1:02    1.2 GB  12 Nov    │
 │   ✨ Takes           │  🎵 Theme                        2:14     24 MB  10 Nov    │
 │ 💻 This PC           │  🖼 Logo                            —    140 KB   9 Nov    │
 │   🖥 Desktop         │                                                              │
 │   ⬇ Downloads        │                                                              │
 │   🎞 Videos          │                                                              │
 ├──────────────────────┴──────────────────────────────────────────────────────────────┤
 │ 4 items · 1 selected · 812 MB                                                       │
 └─────────────────────────────────────────────────────────────────────────────────────┘
```

**209. Explorer layout: a folder tree on the left, contents on the right, an address bar on top.** Back, Forward and Up buttons, a
clickable breadcrumb ("This project ▸ Footage ▸ Day 1"; click a part to go there, click the empty end to type a path), search on the
right that searches the folder you're in. The tree collapses when the pane is narrow (a ▸ button brings it back).
- Why simpler: it looks and behaves like the file manager Kash already uses every day.
- Files: `src/ui/library.rs` (5,596 lines: split the view into `explorer_tree`, `explorer_view`, `address_bar`), `src/ui/app/library_pane.rs`. Size: **L**

**210. One tree for the project and the disk: the Media Browser merges in.** The tree has Quick access (Recent, linked folders, pinned
folders), This project (bins, sequences, smart bins) and This PC (Desktop, Downloads, Videos, drives). Browsing a disk folder shows
its files with the same rows; dragging them into a project folder or the timeline imports them. `Pane::MediaBrowser` stays as a serde
name and opens the Media pane at This PC. This replaces change 45's "Project | Browse" switch.
- Files: `src/ui/library.rs`, `src/ui/layout.rs` (`#[serde(alias)]`, `drop_retired`), `src/engine/linked_bins.rs`, `src/engine/library.rs`. Size: **M**

**211. Details view with real columns.** Name (left, truncates with "…", full name in the tooltip), then Duration, Size, Date and Type,
**right-aligned**, at fixed widths; headers click to sort and drag to resize; columns that don't fit drop off from the right instead of
overflowing. Built on `ui::list_rows` (section AB), so nothing ever crosses into the next pane.
- Files: `src/ui/library.rs` (row and column drawing, `library_columns`), `src/ui/list_rows.rs`. Size: **M**

**212. Icons view by default for new users.** Big thumbnails with the name under them (two lines, then "…"), the duration in a small pill
on the thumbnail's corner, hover to scrub a video. Sizes: Medium / Large / Extra large, from View ▾ or Ctrl+wheel.
- Files: `src/ui/library.rs` (grid view), `src/settings.rs` (default). Size: **S**

**213. Colour icons that look like real things.** A manila folder, a film strip for video, a music note on a blue square for audio, a
photo with a mountain for images, a stack of film frames for sequences, a title card for text and templates, a starred folder for smart
bins, the same folder greyed with a red ✕ for offline media, a desktop, a download arrow, a drive. Drawn by the painter with gradients and a
highlight (change 186's helper), so they cost no image data and scale to any size. The colour icon set from change 180 can replace them.
- Files: new `src/ui/file_icons.rs`, `src/ui/library.rs`, `src/theme.rs`. Size: **M**

**214. A toolbar of big buttons with icons and words.** [＋ Import] (a big coloured button; its ▾ has Files…, Folder…, From URL…, Record),
[New folder], then on the right [View ▾] and [Sort ▾]. All 32 pt tall. Today's Filter ▾ joins the search box as a ▾ inside it, with the
active filters as chips under it (exists).
- Files: `src/ui/library.rs` (`header` 1705-1745). Size: **S**

**215. Explorer keys and clicks.** Double-click a folder to open it, a file to show it in the Preview. Enter adds the selection to the
timeline (change 64). F2 renames in place, Delete removes from the project (with Undo), Backspace or Alt+Up goes up, Ctrl+C / Ctrl+V copy
items between folders, drag to move, Ctrl+drag to copy, Shift / Ctrl click to multi-select, and drag a box on empty space to select.
- Files: `src/ui/library.rs`, `src/hotkeys.rs` (pane-scoped keys only while the Media pane has focus). Size: **M**

**216. Right-click in Explorer's order.** File: Open, Add to Timeline, Show in Preview · Rename, Delete · Color ▸ · Show in folder · Properties.
Folder: Open, New folder, Rename, Delete, Properties. Empty space: View ▸, Sort ▸, New folder, Import…, Paste. Everything else goes to More ▸.
- Files: `src/ui/library.rs` (`asset_menu` 3147, `sequence_menu` 2876, `empty_menu` 1875). Size: **S**

**217. Properties is a card, not text in the row.** Path, codec, resolution, frame rate, audio, proxy state, where it's used, description and
tags show in a Properties flyout (Alt+Enter, as in Explorer). The rows carry only the name and the columns.
- Files: `src/ui/library.rs`, `src/ui/flyout.rs`. Size: **S**

**218. A status bar at the bottom of the pane.** "4 items · 1 selected · 812 MB", as in Explorer. Counts leave the header.
- Files: `src/ui/library.rs`. Size: **S**

**219. Badges are small icons, not words.** A green check = used on the timeline, a lightning bolt = proxy ready (a ring while building), a red
✕ = offline, a link = linked folder. Tooltips say the words.
- Files: `src/ui/library.rs`, `src/ui/file_icons.rs`. Size: **S**

## Z. Colours and markers you'll actually use (changes 220-227)

**220. "Labels" become "Colors": eight fixed colours, names optional.** Red, Orange, Yellow, Green, Blue, Purple, Pink, Grey, in that order
everywhere, the same swatches for clips, media, markers and tracks. A name per colour stays possible ("Interview", "B-roll") in Project
Settings, but nothing needs one. The data stays `label: u8` with `Project.labels`; only the UI and words change.
- Why simpler: one row of eight swatches, never a label editor first.
- Files: `src/model/marker.rs` (`default_labels` order and colours), `src/ui/timeline/menus.rs` (`label_menu`), `src/ui/library.rs` (`label_menu` 1070), `src/ui/markers_ui.rs`, `src/ui/planner.rs`. Size: **S**

**221. Colour in one click.** Right-click ▸ a row of eight swatches as the menu's first line (no submenu), the radial Edit ring gets a Color
item that opens the swatch ring, and the bubble understands "make these red". The clip's whole body is tinted with its colour, not just a stripe.
- Files: `src/ui/menu.rs` (a `swatch_row` widget; `timeline/menus.rs:38` has one to reuse), `src/ui/radial.rs`, `src/ui/timeline/paint.rs`. Size: **S**

**222. `M` always adds a marker on the ruler at the playhead.** No more turning into a clip marker when a selected clip is under the playhead
(`actions.rs:367-380`). A clip marker is right-click a clip ▸ Add marker on clip. Pressing `M` again while playing drops one per press (as today).
- Why simpler: one key, one result, every time.
- Files: `src/ui/app/actions.rs` (`AddMarker`), `src/ui/timeline/menus.rs` (`AddClipMarker` row), `src/hotkeys.rs`. Size: **S**

**223. A flag button to add a marker, and click-to-edit.** A flag icon at the left of the timeline toolbar adds a marker at the playhead.
Right-click on the ruler ▸ Add Marker Here adds one at the pointer. Clicking a marker opens a small flyout: name (typed straight in),
the eight colour swatches, a note, Delete. Drag the marker to move it, drag its right edge to make it a range.
- Files: `src/ui/app/timeline_pane.rs`, `src/ui/timeline/mod.rs` (marker click → flyout), `src/ui/flyout.rs`. Size: **S**

**224. Markers never vanish silently.** When markers are hidden (Show / Hide Markers, `Ctrl+8`), the status line says "Markers hidden" as a
button that shows them again. Adding a marker while they're hidden shows them.
- Files: `src/ui/status_bar.rs`, `src/ui/app/actions.rs`. Size: **S**

**225. The rare marker fields go behind More.** Icon, done, author, duration as a number and sequence scope move to the flyout's More fold.
Comments (markers with an author) look like speech bubbles on the ruler so they read as comments, not markers.
- Files: `src/ui/flyout.rs`, `src/ui/timeline/mod.rs` (marker paint). Size: **S**

**226. Markers list is a rail flyout, not a pane trip.** The Markers list (core view from change 130) opens from the rail or from the status
line's "12 markers" count, as a flyout with search and the list; click a row to jump.
- Files: `src/ui/markers_ui.rs`, `src/ui/side_rail.rs`. Size: **S**

**227. Effect zones and range markers look different from markers.** A range marker is a soft coloured band on the ruler with its name in it;
an effect zone is a hatched band in its track with an "fx" chip. Today both read as similar ranges.
- Files: `src/ui/timeline/marker_range.rs`, `src/ui/timeline/zone_lane.rs`. Size: **S**

## AA. Menus, the top bar and names you can search (changes 228-235)

**228. Undo and Redo say what they'll undo.** Two big arrow buttons left of the page tabs, with tooltips "Undo Delete 2 clips" / "Redo Split".
The undo labels already exist (`push_undo_labeled`). The other unlabeled top-bar icons get the same treatment: a tooltip naming what happens.
- Files: `src/ui/app/menus.rs` (`menu_bar` 147-196), `src/ui/app/actions.rs` (read the top undo label). Size: **S**

**229. No two rows that do the same thing.** Audit every right-click and menu bar menu: one row per outcome. Delete and close gap vs Delete and
leave gap become one Delete (change 61) with Ripple Delete under More; Link and Group are one "Group" submenu (already partly); Copy / Paste
Attributes leave the first level; Add Transition at start / at end / at cut become one "Add Transition" (it picks the nearest cut). A test
fails when one menu builder pushes the same `Action` twice.
- Files: `src/ui/timeline/menus.rs`, `src/ui/app/menus.rs`, `src/ui/library.rs`, `src/ui/menu.rs` (a debug-only duplicate check), a test in `src/ui/app/tests.rs`. Size: **M**

**230. One naming rule for every action.** Verb first, then the thing: "Split Clip", "Add Marker", "Close Gap". No "Toggle": the menu's tick
and the palette's "On / Off" show the state ("Snapping"). No "Selected" / "Selection" when the selection is the default target. "…" only when
a window or flyout opens. No slashes, arrows or brackets (change 107). The same word for the same thing: Clip (not item), Media (not asset), Delete
(from the timeline) vs Remove (from the project). A test lints every `Action` label against the rule.
- Files: `src/hotkeys.rs` (labels only; ids stay, so rebinds and scripts keep working), `src/ui/cheatsheet.rs`, a lint test. Size: **M**

**231. Search finds things by what people call them.** Each Action gets a few search words: Split ← cut, razor, blade, chop; Speed ← faster,
slower, slow motion, retime; Volume ← louder, quieter, gain; Add Marker ← flag, bookmark; Delete ← remove, erase. The palette also matches the
menu path ("Clip ▸ Speed"), forgives one typo, and ranks recently used rows first. Each row shows its shortcut and where it lives ("Clip ▸ Speed").
- Files: `src/hotkeys.rs` (a `keywords` column in `actions!`), `src/ui/palette.rs` (`fuzzy_score` gains a one-edit fallback; rows carry a path), `src/ui/app/palette_ctl.rs`. Size: **M**

**232. Settings in the same search.** Typing "snap" shows "Snapping: On" as a row you can toggle; "theme" shows Appearance ▸ Theme and opens it.
Every setting gets a name and a place, so the palette and the Settings search (change 29) share one index.
- Files: `src/ui/palette.rs`, `src/ui/settings_ui/mod.rs` (a static index of setting names → tab and field). Size: **M**

**233. The palette with nothing typed is the radial's tree.** An empty palette shows Select, Playback, Media, Effects, Edit, Panels (the radial's six
slices, same order and items, change 113) as an expandable list you can arrow through. One tree, two ways in: Alt for the mouse, Ctrl+P for the keyboard.
- Files: `src/ui/palette.rs`, `src/ui/radial.rs` (share `RADIAL_DEFAULT`). Size: **S**

**234. One palette key, everywhere.** `Ctrl+P` opens the palette (today's binding) and `Ctrl+K` does too unless the user bound it to something else
(today it is only a fallback). Every hint, doc page and the welcome card say `Ctrl+P`, read from `hotkeys.text(a)`, never typed.
- Files: `src/hotkeys.rs` (542-546), `src/ui/cheatsheet.rs`, `src/ui/onboarding.rs`, `website/docs`. Size: **S**

**235. Menu rows get colour icons at Large size.** At Large (change 177), every first-level menu row shows a colour icon (213's painter), so the eye
can find "scissors" before reading. Normal size keeps the plain icon font.
- Files: `src/ui/menu.rs` (`row`), `src/ui/file_icons.rs`. Size: **S**

## AB. One list system for the whole app (changes 236-245)

**236. Every list uses `ui::list_rows`.** Today 14 files do and the rest draw their own rows. Move the Library, Markers, Inspector properties,
Effects stack, Mixer filters, Captions cues, History, Jobs / Activity, Planner, Gallery list view, Settings ▸ Shortcuts and the Animator's property
list onto it. The helper already gives fixed columns, truncation with "…", right-aligned value columns and drag handles.
- Why simpler: every list looks and behaves the same, so learning one teaches all of them.
- Files: `src/ui/list_rows.rs` (extend: sections, dropdown cells, inline edit), then one PR per list owner. Size: **L**

**237. Rows are things you can click, not text to read.** In every row, the name is a click target (select or open), a value is a click target
(edit it in place: a number drags, a choice opens its dropdown, a colour opens the swatches), and a row's ▸ opens its children. Clicking the text of
a row never does nothing.
- Files: `src/ui/list_rows.rs` (cell kinds: `Text`, `Number`, `Choice`, `Color`, `Toggle`), the lists in 236. Size: **M**

**238. Proper dropdowns everywhere a value is a choice.** A choice shows as a pill with its current value and a ▾ (the whole pill is the click target),
opening a list with icons and a search box past 8 options. Today several choices are menus of checkmarks or rows of radio buttons.
- Files: new `src/ui/dropdown.rs` (one widget over `egui::Popup`), `src/ui/inspector.rs` (10 combo boxes), `src/ui/export_ui.rs`, `src/ui/mixer_ui.rs`, `src/ui/subtitles_ui.rs`, `src/ui/preview.rs` (quality, background). Size: **M**

**239. Group long lists into sections with headers.** A list over 12 rows is split into named sections (Video / Audio / Effects in a property list;
Today / Yesterday in History; Running / Queued / Done in Activity), each collapsible, with a count on the right.
- Files: `src/ui/list_rows.rs` (`section` row kind), the lists in 236. Size: **S**

**240. Icons in the first column.** Every list row starts with a 20 pt icon for its kind (the colour icons from 213), so a list is scanned by shape
before words.
- Files: `src/ui/list_rows.rs`, `src/ui/file_icons.rs`. Size: **S**

**241. Row height and spacing from one place.** 28 pt rows at Normal, 32 at Large, 8 pt between sections, the same indent per nesting level.
- Files: `src/theme.rs` (`Sizes`), `src/ui/list_rows.rs`. Size: **S**

**242. Hover shows the row's actions, right-click shows the rest.** At most two icon buttons appear on the hovered row's right end (Delete, ⋯); every
other verb is in the row's right-click. No row ever shows a strip of buttons at rest.
- Files: `src/ui/list_rows.rs`. Size: **S**

**243. Empty lists say what to do, with a button.** "No markers yet · [Add marker]", "No effects · [+ Add effect]". The same `empty(…)` helper everywhere.
- Files: `src/ui/list_rows.rs`. Size: **S**

**244. Keyboard in every list.** Up / Down move, Enter opens or edits, Space toggles, F2 renames, Delete deletes, Alt+Up / Down reorders (exists in the
helper), type-ahead jumps to a row by its first letters.
- Files: `src/ui/list_rows.rs`. Size: **S**

**245. A list test.** For each list in 236, render it at 240 pt wide with long names and check nothing paints outside its rect and every value column
lines up.
- Files: `src/ui/list_rows.rs` tests, `src/ui/app/tests.rs`. Size: **S**

## AC. Tracking, rebuilt around one button (changes 246-250)

**246. Track from the Preview.** Select a clip, click "Track" (clip right-click, the radial Effects ring, or a target icon on the Preview's tool rail):
a box appears around the middle of the picture. Drag it onto the thing to follow and press Enter or "Track ▶". The clip is the selected one, no
picking step. Point vs area is decided by the box size (a small box tracks a point).
- Why simpler: three decisions before anything happens become one drag.
- Files: `src/ui/tracking_ui.rs`, `src/ui/preview.rs` (box handles; the old grab-the-centre bug fix stays), `src/ui/app/preview_pane.rs`. Size: **M**

**247. Watch it track, fix it where it slips.** While tracking, the box follows the picture live and a progress bar sits under the Preview. When it's
done the path shows as a dotted line over the frame with a dot per frame; drag a dot to fix a frame, and "Track from here" re-tracks onward from that
frame.
- Files: `src/ui/tracking_ui.rs`, `src/ui/preview.rs`, the tracking job glue. Size: **M**

**248. Attach in one click.** When it's done the flyout shows "Attach: Title · Blur · Clip · Pin a shape". Title adds a text clip that follows the
path; Blur adds a blur mask that follows it; Clip makes a chosen clip follow it. Each is one undo step.
- Files: `src/ui/tracking_ui.rs`, `src/model` (path links exist), `src/ui/app/edit_ops.rs`. Size: **M**

**249. Advanced settings stay, behind More.** The 3 sliders (search area, smoothing, confidence), the path list and "Use selected clip" pinning live in
the flyout's More fold.
- Files: `src/ui/tracking_ui.rs`. Size: **S**

**250. A tracked path is visible on the timeline.** A clip that follows a path shows a small target badge; clicking it selects the path and shows it on
the Preview.
- Files: `src/ui/timeline/paint.rs`. Size: **S**

## AD. Curves, rebuilt to be readable (changes 251-256)

**251. One property at a time by default.** Curves opens on the property you last touched in the Inspector (or the first animated one), drawn large,
with its name as a dropdown at the top (change 238) listing only animated properties first, then the rest under "Not animated". Showing several curves
at once is a checkbox in ⋯.
- Why simpler: today's left list of every property with swatches and checkboxes is the first thing you have to deal with.
- Files: `src/ui/curves.rs` (2,189 lines: split into `property_picker`, `graph`, `key_toolbar`). Size: **M**

**252. Easing presets as big buttons.** Select keys, then click one of six pictured buttons under the graph: Linear, Ease in, Ease out, Ease in-out,
Bounce, Hold. Each button draws its curve shape. Today easing is in a right-click menu.
- Files: `src/ui/curves.rs`, `src/model` (`Ease` exists). Size: **S**

**253. Add, move and delete keys without memorising gestures.** A "+ Key at playhead" button, drag to move, Delete to delete; the graph shows a dot
under the pointer where a double-click would add a key. Ctrl+click and band-select stay for experts; the cheat sheet lists them.
- Files: `src/ui/curves.rs`, `src/ui/cheatsheet.rs`. Size: **S**

**254. Values in units, with a readable grid.** The y axis reads in the property's own units (%, px, °, dB), the grid lines land on round numbers,
the time axis matches the timeline's ruler, and the hovered key shows "0:12.04 · 120 %" in a small tag. "Set Value…" becomes typing into that tag.
- Files: `src/ui/curves.rs`. Size: **S**

**255. Fit the view automatically.** The graph frames the curve's keys with a margin when it opens and when keys change, like the timeline's auto-fit
(change 3); `F` refits while the graph has focus (pane-scoped, so it doesn't clash with full screen, change 80); wheel zooms around the pointer (same as the timeline, change 1).
- Files: `src/ui/curves.rs`. Size: **S**

**256. Curves inside the Inspector.** Each animated property in the Inspector gets a small curve thumbnail on its row; clicking it expands an inline graph
under the row (the same widget), so the Curves pane is only needed for big edits.
- Files: `src/ui/inspector.rs`, `src/ui/curves.rs` (graph widget usable at any size). Size: **M**

## AE. The Inspector, decluttered (changes 257-262)

**257. Tabs for the big groups, sections inside.** The Inspector gets four icon tabs at the top, shown only when they apply: Video (Transform,
Crop, Blend, Speed), Audio (Volume, Fades, Clean up), Color, Effects. Text, Shape, Mask and Path add their own tab when the clip has them.
Inside a tab, sections as today. That replaces one long scroll of 20 section kinds.
- Files: `src/ui/inspector.rs` (1170-1540), `src/ui/inspector_audio.rs`, `src/ui/inspector_text.rs`. Size: **M**

**258. Every property is one aligned row.** [icon] [name] [value: drag or dropdown] [◆ keyframe] [↺ reset on hover]. Labels at one x, values at
one x (the existing form rule), all on `ui::list_rows` (236). No row has more than one line.
- Files: `src/ui/inspector.rs`, `src/ui/list_rows.rs`, `src/ui/mod.rs` (keyframe button). Size: **M**

**259. Linked pairs become one row.** Scale X / Y, Position X / Y, Crop left / right / top / bottom and Fade in / out show as one row with two or four
small fields and a 🔗 link; unlink to edit separately.
- Files: `src/ui/inspector.rs`, `src/ui/inspector_audio.rs`. Size: **S**

**260. The header says what you're editing, big.** A 48 pt header with the clip's colour icon, its name (click to rename), its colour swatch,
enabled toggle, and one muted line "V1 · 0:12.04 · 0:41". With several clips: "3 clips" and the shared fields (change 95).
- Files: `src/ui/inspector.rs`. Size: **S**

**261. Only changed things stand out.** Values that differ from the default show in the accent colour with ↺ on hover; untouched sections show a
faint "default" tag in their header, so a scan shows what was done to a clip.
- Files: `src/ui/inspector.rs`. Size: **S**

**262. "Add" is one button per tab.** Video tab: + Mask, + Crop. Effects tab: + Add effect (change 93). Audio tab: + Filter. Today add-buttons
are scattered through sections.
- Files: `src/ui/inspector.rs`, `src/ui/effects_ui.rs`, `src/ui/inspector_audio.rs`. Size: **S**

### Before / after, part 4

| | Before | After |
|---|---|---|
| Recording again | find Retake in the Voiceover pane; it deletes the last take | press Record again; takes stack; ◀ ▶ on the clip; ↺ restarts mid-take |
| Opening a tool | open a pane, arrange it, close it | click its button; a flyout shows while you use it, then slides away |
| Inspector with nothing selected | project settings form | hidden (Auto); Project Settings has its own flyout |
| Side panels | docked tab groups | a vertical rail on the right, slide-in on click |
| Library + Media Browser | two panes, small text buttons, left-aligned text that overflows | one Explorer: tree, address bar, right-aligned columns, big buttons, colour icons |
| Colours on things | a label editor and named labels | 8 swatches in one click |
| `M` | ruler marker or clip marker, depending on selection | always a ruler marker |
| Palette search | subsequence over labels | keywords, menu path, one typo, settings, recent first; empty = the radial's tree |
| Lists | 14 of them on the shared rows | all of them, clickable cells, real dropdowns, sections, icons |
| Tracking | pick clip, place box, pick mode, tune sliders | select, drag the box, Track, Attach |
| Curves | every property listed with checkboxes first | the property you were editing, big; easing as pictured buttons |
| Inspector | one long scroll, 20 section kinds | 4 tabs, one aligned row per property |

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

**Wave 6: part 2 quick wins (all S)**
62, 64, 65, 66, 67, 68, 69, 70, 72, 73, 74, 76, 77, 79, 80, 81, 82, 83, 84, 85, 87, 89, 90, 94, 99, 102, 103, 105, 106, 107, 109, 122, 124, 125, 127, 130, 131, 132.
Owners: `timeline-ux`, `viewer`, `media`, `panels`. Change 122 (Voiceover) and 125 (audio homes) go first because Kash named them.

**Wave 7: the radial menu (S/M)**
111-120 in order: 111 (open, cancel, chord rules) and 112-115 ship together as one PR; 116 (flick), 117 (keys),
118 (customise), 119 (trigger choice) and 120 (first-use chip) follow.
Owner: `radial`. Gate: a test per chord that must still work with Alt held (`Alt+1..6`, `Alt+X`, `Alt+S`, Alt+drag slip,
Alt+wheel track height); `assert_no_idle_repaint_radial`; a `ToolDef` row for `ShowRadial`.

**Wave 8: core views for the heavy panels (M)**
121 (the helper and pin list) first, then 123, 126, 128, 129, 133, 134, 135, one PR per panel so they never share a hunk.
Owner: `panels`.

**Wave 9: the bigger M/L items**
61, 63, 71, 75, 78, 86, 88, 91, 92, 93, 95, 96, 97, 98, 100, 101, 104, 108, 110.
Owners: `timeline-ux` (61, 63, 71), `viewer` (75, 78, 104), `media` (86, 88, 108), `inspector` (91-95),
`chrome` (96, 97, 98, 100, 101, 110). Gate: the perf gate for 75 and 78; a layout and settings round-trip for every migrated default.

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

**Wave 10: Activity, size and the desktop link (S first)**
174, 175, 176, 177, 157, 159, 160, 162, 163, 137, 142, 143, 183, 184, 181, 190, 191.
Owners: `chrome` (174-177, 181-184), `assistant` (137, 142, 143, 157-163). Gate: Activity opens from all three old pane names;
a desktop session (a scripted MCP client in a test) receives a request with `assistant.wait` and its `assistant.reply` shows in the chat.

**Wave 11: the bubble and pointing as text**
136, 138, 139, 141, 144, 145, 146, 147, 152, 153, 154, 155, 156, then 140, 148, 149, 158, 161.
Owner: `assistant` (bubble, chips, tools) with `timeline-ux` for 148 and `viewer` for 149. Gate: `assert_no_idle_repaint_assistant_bubble`;
keys typed with the bubble visible but unfocused still reach the timeline; the perf gate with the bubble open.

**Wave 12: annotations, training data, Project Data**
150, 151, 164, 165, 166, 167, 168, 169, 170, 171, 172, 173.
Owners: `assistant` (150, 151, 164-167), `panels` (168-173). Gate: every recorded example replays to the same project in the headless check.

**Wave 13: the Aero look**
185, 186, then 178, 179, 180, 182, 187, 189, 192, and 188 last (the live-glass L).
Owner: `look`. Gate: contrast test, screenshots of every page in Aero, Aero Night and Flat viewed by eye; the perf gate in Full effects with
the bubble and radial menu open; compatibility mode renders Flat.

**Wave 14: part 4 quick wins (all S)**
222, 224, 220, 221, 228, 234, 203, 197, 198, 199, 212, 214, 216, 217, 218, 219, 223, 225, 226, 227, 233, 235, 252, 253, 254, 259, 260, 261, 262,
239, 240, 241, 242, 243, 244, 245, 249, 250, 206, 207, 208, 201.
Owners: `timeline-ux` (222-227), `chrome` (203, 228, 233-235), `media` (212-219), `inspector` (252-262), `lists` (239-245).
Change 222 (`M` always on the ruler) goes first: it is one function and removes the inconsistency Kash hit.

**Wave 15: flyouts, takes and the rail**
193 first (the helper), then 194, 196, 200, 202, 204, 205, and 195 (takes, the L) once 193 and 194 are in.
Owners: `flyouts` (193, 200, 201), `record` (194-199), `chrome` (202-208). Gate: no docked panel's rect changes when the Inspector slides in or
out (a layout test); a voice take, a restart and a second take over the same range leave exactly one active take and keep the others.

**Wave 16: Explorer and lists**
236 (helper first, then one PR per list), 237, 238, 209, 210, 211, 213, 215.
Owners: `lists` (236-238), `media` (209-215). Gate: change 245's narrow-width test on every list; old layouts naming `MediaBrowser` open the Explorer.

**Wave 17: search, menus, Tracking, Curves, Inspector**
229, 230, 231, 232, 246, 247, 248, 251, 255, 256, 257, 258.
Owners: `chrome` (229-232), `tracking` (246-248), `inspector` (251-258). Gate: the label lint and the duplicate-row test pass; scripts and keymaps
that use old action ids still work (ids never change, only labels).

### Top 10 quick wins, part 2 and the radial menu

1. Voiceover becomes one big Record button and a meter (122).
2. Hold Alt for the radial menu, with the six fixed slices (111, 112, 113).
3. Every heavy panel gets a core view plus one More fold (121, then 126-132).
4. `Enter` or a double-click adds a library item to the timeline (64).
5. The transport shrinks from about 15 controls to 6 (73).
6. Files dropped on any pane import (81).
7. Volume lines, fade handles and keyframes show only on the hovered or selected clip (66, 67).
8. The Import Report opens only when something went wrong (83).
9. Bracketed asides leave the labels, guarded by a test (107).
10. Audio jobs each get one home, and the Audio page opens on the Mixer and Inspector (125).

### Top 10 quick wins, part 3

1. Jobs, Rendering and Performance become one Activity panel with one button (174, 175).
2. Large size by default for new users (177).
3. `assistant.reply` and `assistant.ask`, so desktop sessions answer inside the editor (159).
4. "Desktop app" as a plain Send-to choice, plus the status-line link indicator (157, 162).
5. A ready-made "Work with Simple Editor" prompt for the desktop side (160).
6. The context tray: every chip visible, with the exact text on hover (142).
7. "Ask the assistant…" on every right-click (143).
8. Bigger default tracks (183) and clear on/off states (184).
9. Effects: Full / Light / Flat switch, ready before Aero lands (191).
10. Rate a result with 👍 / 👎 (164), the first step of training data.

### Top 10 quick wins, part 4

1. `M` always adds a marker on the ruler (222).
2. Colours are one row of eight swatches on right-click (220, 221).
3. Undo and Redo say what they'll undo (228).
4. Project Settings gets its own flyout; the Inspector stops showing it (203).
5. Count-in, pre-roll and the 4-second "Keep · Again" card after a take (197, 199).
6. Media pane: Icons view, big Import / New folder buttons, Explorer right-click order, a status bar (212, 214, 216, 218).
7. Badges become small icons with tooltips (219).
8. Easing as six pictured buttons in Curves (252).
9. Linked pairs as one Inspector row, and changed values highlighted (259, 261).
10. Empty lists say what to do with a button, and hover shows at most two row actions (242, 243).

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
- **Don't let the radial menu steal an Alt chord or an Alt drag.** It opens only on Alt held alone; a key or click during
  the hold always wins.
- **Don't reorder menus, rings or panels by usage.** Slots stay put; the user pins what they want (118, 121).
- **Don't make "More" a dumping ground with no way back.** Every control in a More fold keeps its Action, its palette row
  and its MCP tool, and can be pinned into the core view.
- **Don't let the bubble steal keys or appear during playback.** It takes focus only when clicked.
- **Don't send context the user can't see.** Every chip is in the tray, its exact text on hover.
- **Don't record or export training data unless the user turned it on**, and never send it anywhere.
- **Don't write the desktop app's config without showing the entry and backing up the file**, and never touch other servers in it.
- **Don't put vendor names in prompts, tool descriptions or skill text**, even with the desktop connection.
- **Don't blur anything per frame while playing**, and never put glass behind the Preview picture or the timeline lanes.
- **Don't switch existing users to Aero or Large.** New installs only; everyone else gets a one-time "Try the new look" toast.
- **Don't throw a take away.** Recording again stacks a new take; deleting one is always the user's choice.
- **Don't resize docked panels when the Inspector or a rail panel slides in.** They overlay; the layout stays put.
- **Don't change action ids while renaming labels.** Rebinds, scripts, MCP `ui.action` calls and keymaps depend on them.
- **Don't let a flyout trap the keyboard.** Esc closes it, and keys go back to the timeline as soon as it closes.
- **Don't build a second list widget.** Extend `ui::list_rows`; every list goes through it.
- **Don't move a panel's data or behaviour while slimming its view.** Core views change what is drawn first, never what a
  setting does or what the project stores (the simplify rule: opening a panel never changes data).

## Change count

**262 numbered changes.**
- Part 1 (60): A Timeline 1-22, B UI 23-38, C Layout 39-44, D Panels 45-50, E What's going on 51-60. Sizes: 43 S, 16 M, 1 L.
- Part 2 (50): F Timeline 61-72, G Viewer 73-80, H Media 81-88, I Inspector 89-95, J Windows 96-100, K Pages 101-106, L Words 107-110.
- Part 2, added on request (25): M Alt radial menu 111-120, N Panels that show only what you need 121-135.
- Part 3 (57): O Assistant bubble 136-146, P Context as text 147-156, Q Desktop app over MCP 157-163, R Training data 164-167,
  S Project Data 168-173, T Activity 174-176, U Bigger and clearer 177-184, V Aero and glass 185-192.
- Part 4 (70): W Flyouts and takes 193-201, X Inspector and rail 202-208, Y Explorer 209-219, Z Colours and markers 220-227,
  AA Menus and search 228-235, AB Lists 236-245, AC Tracking 246-250, AD Curves 251-256, AE Inspector 257-262.


# Skydive walk: import, edit, export through the visible UI

Commit 5bf3bc7, window 1280x800 pt (2560x1600 px), looked at full size and shrunk to about 1000-1280 px.
Evidence: `ux/flows-*.png` (names in brackets below). "Reproduced" = driven in the running app; "code" = read in the source only.

How it was driven: `--screenshot` plus the app's own `ui.input` / `ui.screenshot` tools on a throwaway profile (synthetic egui
events inside the app, as `scripts/docs-shots.ps1` does). `ux/drive.py <steps.py> <WxH> <project>` repeats any of it.

**Not exercised:** native open / save panels, a real desktop, macOS key names, real typing through the OS. Icons drew as "?".

**The screenshot runs take the user's keyboard focus on macOS** even with `SE_BACKGROUND=1`. `lsappinfo` reported simple-editor as the
front app, and one early run of mine showed edits I never sent, most likely the user's typing. All later runs used `ux/quiet.dylib`
(`DYLD_INSERT_LIBRARIES`), which left the user's app in front in the one check I made. `src/mac/launch.rs` now appears to fix this in the repo.

## Findings

### Blockers (a normal step silently damages the edit, or lands somewhere else)

| id | where | what happens | why it stops Skydive | smallest additive fix |
|---|---|---|---|---|
| B1 | `ui/app/actions.rs:216` (AddText), `:679` (`add_text`); field at `ui/inspector_text.rs:232` | Reproduced. After Add Text Clip nothing has keyboard focus, so the next typed letters are shortcuts. HELLO WORLD cut the title from 5.0 s to 0.2 s, set Out, started playback and switched to the Draw tool. [ty] | Typing right after adding a title is the natural step; the damage looks like unrelated edits | After both adds, focus `inspector_text_body` with its text selected (one-shot flag read by `inspector_text::section`; same `request_focus` pattern as `inspector.rs:2385`) |
| B2 | `ui/timeline/mod.rs:1363-1377` (`Sense::drag`), `ui/timeline/gestures.rs:706` | Reproduced. An 8 pt band along the volume line of every audio clip takes a plain click as a drag: the clip is NOT selected and its gain jumps to the pointer, up to 4 pt = about 7 dB per click. A run of clicks took a clip to -45.8 dB. No toast. [v0] | At normal height the band is about a sixth of the clip and sits where one would click | Use `click_and_drag`; on `clicked()` select the clip; start Volume only after the pointer moves past `DRAG_SLOP` (`ui/mod.rs:680`) |
| B3 | `ui/app/trim_actions.rs:70`, `model/ops/trim.rs:101` | Reproduced. Trim Start / End to Playhead (Q / W) with the playhead outside the selected clip collapses it to 0.001 s: invisible, still there. Both keys trim only the video; its linked audio keeps full length. Dragging an edge trims both. [wtrim, qtrim] | The only trim without a drag; it desyncs sound and can make a clip vanish | Refuse with a toast unless the playhead is inside the clip; run over `expand_links` like `do_slip` (`trim_actions.rs:83`) in one `commit` |
| B4 | `ui/app/mod.rs:1425`, `ui/timeline/mod.rs:287` | Reproduced. Home > Blank, New Project and a project with only library media open zoomed to about 1.4 s across the window (`zoom_to_fit(0)` clamps to 1 s). An 8 s clip runs off screen, a second one lands out of view; a drop about 140 pt from the start left a 0.17 s gap. [blank, l-drag, add1] | First clip of every new project; cuts and later clips cannot be seen | Fit at least 30 s when the timeline is empty; run Zoom to Fit when the first clip lands |
| B5 | `ui/app/feedback.rs:172-175`, `:189` | Reproduced. The "Deleted 2 clips - Undo" toast stays up to 10 s after Undo was already used. Its Undo then removed the previous edit too (a split). It also stays over the Home page. [un1, un2] | It looks like the button for the last action, and quietly loses work | Drop toasts carrying `Action::Undo` on any undo, redo or new edit, and in `set_project` |

### Slow

| id | where | what a screenshot shows | why it slows | smallest additive fix |
|---|---|---|---|---|
| S1 | `ui/preview.rs:1006` (`new_text` only from a drag) | Reproduced. With T lit, a click on the picture does nothing; only a drag makes text. [t-click] | Click and type is the usual habit | On `clicked()` report `new_text` at that point; B1's focus does the rest |
| S2 | `ui/library.rs:258`, `:2961`, `:3102` | Placing a clip is Enter, a drag or a right-click row. No visible button, nothing in the Clip menu. Double-click opens Source instead. [l-ctx, l-dbl] | Main step after import, invisible in a still | "Add to Timeline" button under the Library list and row in Clip menu, on while an item is selected; same `add_to_timeline` path |
| S3 | `ui/timeline/gestures.rs:527`, `arm.rs` Body row | Reproduced. Dragging a clip over its neighbour snaps back with no message. Only working order change found: Cut, Home, Edit > Paste Special > Paste Insert. [reord, ro2] | Reorder looks broken | Clip menu "Move Earlier" / "Move Later" reusing `magnetic_move` (`model/ops/trim.rs:573`); toast when a drop is refused |
| S4 | `ui/preview.rs:718`, `:731` | Reproduced. Clicking the timecode opens it with the caret at the end and nothing selected: typing 5 gives 00:00:00:005, 5 frames. "5:00" means 5 minutes and stops at the end. Number fields do select all. [tc5, tc5c] | Exact seek needs a hidden Select All | Select all on open, as `DragValue` does |
| S5 | `ui/app/mod.rs:1428`, `:1869`; bar in `ui/app/menus.rs:147` | The project name and unsaved mark go only to the OS title, and the window has no OS title bar. On the Edit page nothing says which project or whether it is saved; the 10 s toast is the only sign. [f0, saved] | Cannot confirm Save | Draw `App::title()`'s name and mark in the free space right of the pages |
| S6 | `ui/export_ui.rs:1010`, `:983`; `ui/inspector.rs:499` | Two rows named Format and two named Resolution. The first pair changes the PROJECT; MP4 / MOV is a long scroll further down, with a scrollbar only while scrolling. [xc2, xc3] | First match changes the project instead of the file | Turn the output bar's ".mp4" text (`export_ui.rs:1473`) into the same `FORMATS` combo |
| S7 | `ui/export_ui.rs:1465-1492`, `:1500`, `:1674` | Name and folder are in the bar, but Export... still opens a save panel. At 1280 the folder button and the time estimate are cut by the pane edge; the folder shows its last part only, or "Choose...". [x-page] | Same answers twice; the target is not readable | "Export Now" beside Export..., on once a folder is set, through `build_choice` with `out_folder`; ask before replacing a file. Let the row wrap |
| S8 | `ui/app/files.rs:578`, `ui/app/render_pane.rs:28`, `ui/jobs_ui.rs:112` | Reproduced. "Export finished in 0:05.4" shows no name or path and goes after 10 s. Then Rendering says "No export running" and Jobs "No background jobs"; Recent is off and keeps rows 60 s. [xj-done] | Look late and there is no sign it worked or where the file is | In the idle Rendering pane show `export_fix.last_done` (`export_fix.rs:80`): path, Open Folder, Play. Put the file name in the toast |
| S9 | `ui/app/whatsnew.rs:16`, `ui/app/boot.rs:51`, `ui/app/home_ctl.rs:59` | First launch shows Home, What's New over its Blank card, and Welcome over both: 5 clicks before starting. The last card still offers Explorer and the registry. [h1, h13] | Three layers, buttons partly covered | No What's New when `last_seen_version` is empty; hide the Explorer box on macOS |
| S10 | `ui/timeline/mod.rs:1248` | Selected clip = 2 pt inside outline, linked = 1 pt. Accent against the audio clip is 1.04:1, against the video clip 1.31:1; at 1280 px it nearly vanishes. [e-split] | Cannot tell what Delete will hit | Add a light outer edge, and a header strip in the accent colour |
| S11 | `src/theme.rs`, all checkboxes and radios | Unticked box against the pane is 1.14:1 (measured). Reverse, Keep pitch, Bold, Recent look like bare text. [v0] | The control is invisible until ticked | A 1 pt stroke on the inactive box |
| S12 | `ui/inspector.rs:1101` | Start and length are one grey text line ("V1 - 00:00:08:00 - 6.0 s"), not editable. | No exact trim or place without a drag | Start / End / Duration fields using `parse_timecode` (`ui/mod.rs:842`), over linked clips |
| S13 | `ui/app/menus.rs:292`, `ui/history_ui.rs:114` | Edit shows bare "Undo" / "Redo"; undo also clears the selection. [e-undo] | Cannot see what it would do | Show the stack entry's label when set ("Undo Delete"); History already derives the rest |
| S14 | `ui/confirm.rs:101-150`, `ui/settings_ui` | Reproduced. Esc does not close "Unsaved changes" or Settings; keys still reach the editor behind (S switched snapping under Settings). [dlg2, snapkey] | Esc fails and edits something | Esc = Cancel, Enter = first button; skip `hotkeys.poll` while a confirm is up |
| S15 | `src/hotkeys.rs:55`, `ui/app/files.rs:452` | "Save (project, or overwrite opened video)". After Open Media..., Save asks to overwrite the original video. Code | Save means two things; Yes cannot be undone | Name it "Save", explanation in the tooltip. In that prompt add "Save Project As..." (`Kind::Choice`) |
| S16 | `ui/app/feedback.rs:165`, `ui/library.rs:2717`, `:3412`, `ui/app/recorder_pane.rs:55` and others | Code. On macOS the toast's Open, and several folder buttons, run a program called `explorer` and ignore the failure. Labels say "Reveal in Explorer". | Dead buttons | `quick_export::open_in_player` / `contextmenu::reveal`; "Reveal in Finder" on macOS |
| S17 | `ui/app/render_pane.rs:90` | Starting an export brings a Rendering tab in front of Library or Export; on the Export page it stays there, hiding the export settings. [ex-run, xj-later] | The pane changes under the pointer | Do not reveal it when Jobs or Export is on screen |
| S18 | `ui/timeline/mod.rs:70-71`, `:1416`; `ui/timeline/header.rs:56` | Targets under 24 pt: clip edge 6 wide, fade handle 10x10 on top of that edge at the corner, volume band 8, transition edge 6, track divider 4, scrollbar 10, header icons 18x16, icon buttons 24x22, menu rows about 22. | Trim against fade is a 6 pt decision | Cover by typed fields (S12); widen edges to 10 pt on clips over 60 pt |

### Polish

| id | where | what | fix |
|---|---|---|---|
| P1 | `ui/app/gpu.rs:70` | "GPU preview: ..." toast on every launch, over the timeline's lower right | Only on a change or a failure |
| P2 | `ui/timeline/header.rs:60` | Solo appears on hover only; also in the header's right-click menu | Always draw it when the column is wide enough |
| P3 | `ui/library.rs:1814` | At 1280 the Library search shrinks to "Sear" | Second row when narrow |
| P4 | `ui/app/menus.rs:477` | Window menu overflows at 800 pt: Plugins and Scripts are cut with no hint; it does scroll | A small down arrow at the edge |
| P5 | `model/ops/editing.rs:72` | A new title may add a V2 row, so every row moves down about 60 pt | None; take a new screenshot |
| P6 | `ui/inspector_audio.rs` | "-0.0 dB" after touching the line | Round to 0 |
| P7 | labels | "Movie Mode (pre-render)", "Render Selection (pre-render)", "Render in Place (bake to new asset)", "Keyboard Shortcuts overlay" explain in the label | Move to tooltips |
| P8 | `src/winpos.rs` `apply_rect` | `--size` is ignored on a profile with no saved window: it opened 1512 wide | Skip start-maximised when a size is given |

## Steps per flow (from the walk; clicks inside native panels not counted)

| flow | shortest visible route | steps | unclear point |
|---|---|---|---|
| First launch | close What's New, Next x3, Finish, Blank | 6 | S9 |
| Import | Import media... in the Library box | 1 + panel | none |
| Place | click item, Enter | 2 | S2, B4 |
| Cut | click clip, click ruler, Clip > Split at Playhead | 4 | with nothing selected it splits every track |
| Trim | click clip, seek inside it, Timeline > Trim > Trim End to Playhead | 5 | B3 |
| Reorder | click clip, Cut, Home, Paste Insert | 6 | S3 |
| Title | Clip > Add > Add Text Clip, click text box, Select All, type | 6 | B1 |
| Sound fade | click clip, scroll Inspector, click Fade out, type, Enter | 5 | none |
| Transition | click right-hand clip, Clip > Transition > Add Last Used Transition | 4 | the name "Last Used" |
| Volume | click clip on its name row, click Volume, type, Enter | 4 | B2 |
| Save | File > Save | 2 | S5 |
| Export | Export page, name, Export... | 3 + panel | S6, S7, S8 |

## Already works: do not rebuild

- Menus: words for every command, shortcuts on the row, greyed when not usable; popups stay open and stayed on screen at 1280x800, submenus and the long clip menu included (`ui/menu.rs`).
- Page switcher, tabs and tools show clear selected states (`layout_ctl::page_switcher`).
- Empty states name the next step: Import media... / Import folder... (`ui/library.rs:1688`); Home rows have Open, Rename and Open Folder, so the double-click is optional (`ui/home_page.rs:286`).
- Number fields: one click selects all, plain typing, Enter commits, result shown (Scale, Volume, Fades, transition Duration) [dv1, dv2].
- No wheel edits met: the timeline scrolls plainly, Ctrl+wheel zooms, Alt+wheel alone resizes a track (`ui/timeline/mod.rs:719`).
- Command Palette (Ctrl+P) runs a command by name with Enter (`ui/palette.rs`) [t-pal].
- Timecode takes hh:mm:ss:ff, mm:ss, +N / -N frames, +1.5s (`ui/mod.rs:842`); it only lacks select-all (S4).
- Selecting a transition shows Kind, Duration, Ease and Remove transition [tr-sel].
- Library right-click has the placing verbs in words (`ui/library.rs:258`); Append at sequence end worked.
- Export progress: percent, elapsed, ETA, Cancel, in Rendering and Jobs; the finish toast has Open Folder, Play, Add to Project.
- Right-click-only actions met here all had another way (menu, key or palette), except the Library verbs other than Add (S2).
- Long press only opens tool groups; right-click does the same (`ui/tools.rs:1180`).

## Draft desktop test cases

For `plans/mac-port/skydive-tests.md`. Written for today's UI, with the safe route round each blocker; simplify as fixes land.
Media: `red-car.mp4` (8 s), `beach.mp4` (6 s), `music.wav` (20 s), all in one folder. On macOS read Ctrl as Cmd once the key names are fixed.
Steps inside native panels are untested.

### T1 First launch and import

1. Start the app. Expect: Home with New and Projects; What's New and Welcome may cover it.
2. Close What's New with its X; in Welcome click Next until Finish, then Finish. Expect: only Home.
3. Click the card Blank. Expect: Edit page, Library box "Drop video, audio or images here".
4. Click Import media.... Expect: the system file panel.
5. Press Cmd+Shift+G, type the media folder, Return; select the three files; Open. Expect: beach.mp4, music.wav, red-car.mp4 in Library with 0:06.0, 0:20.0, 0:08.0. If "Match project to this video?" appears, click Match.

### T2 Place on the timeline

1. Click red-car.mp4 in Library. Expect: row highlighted.
2. Press Enter. Expect: clips named red-car.mp4 on V1 and A1 from 0:00.
3. Timeline > Zoom to Fit. Expect: the whole clip visible, ruler to about 0:08.
4. Right-click beach.mp4 in Library, click Append at sequence end. Expect: beach.mp4 starts at 0:08; right-hand time reads 00:00:14:00 after another Zoom to Fit.

### T3 Cut, delete, undo

1. Click the red-car.mp4 clip on V1. Expect: its name in the Inspector.
2. Click the timecode left of the seek bar, Select All, type `00:00:06:00`, Enter. Expect: red line at 0:06, timecode 00:00:06:00.
3. Clip > Split at Playhead. Expect: two red-car.mp4 clips meeting at 0:06 on V1 and A1.
4. Click the short second part, then Edit > Delete and Close Gap. Expect: beach.mp4 starts at 0:06; toast "Deleted 2 clips".
5. Edit > Undo once. Expect: the short part is back. Do not click the toast's Undo as well.

### T4 Trim and reorder

1. Click beach.mp4 on V1; put the timecode 2 s after its start, as in T3 step 2.
2. Timeline > Trim > Trim End to Playhead (Tail). Expect today: the V1 clip is 2.0 s long, A1 unchanged (B3). After the fix: both 2.0 s.
3. Edit > Undo. Expect: 6.0 s in the Inspector line when the clip is selected.
4. Click beach.mp4, Edit > Cut Clips. Expect: it is gone.
5. Playback > Go to Start, then Edit > Paste Special > Paste Insert (ripple the rest right). Expect: beach.mp4 first, red-car.mp4 after it.

### T5 Title

1. Playback > Go to Start; Clip > Add > Add Text Clip. Expect: "Text" on the picture, a Text clip on V2, a Text section in Inspector.
2. Click inside the box under Text in Inspector, Select All, type `Hello world`. Expect: "Hello world" on the picture and the clip.

### T6 Transition, volume, fade

1. Click the second video clip on V1; Clip > Transition > Add Last Used Transition. Expect: a Cross Fade block on the cut, toast "Cross Fade (1.00 s)".
2. Click that block; in Inspector click Duration, type `0.5`, Enter. Expect: 0.50 s, a narrower block.
3. Add music.wav (T2 steps 1-2). Click its clip ON THE NAME ROW at its top, not on the line below. Expect: music.wav in Inspector.
4. Click the number beside Volume, type `-12`, Enter. Expect: -12.0 dB, the line on the clip lower.
5. Click the number beside Fade out, type `2`, Enter. Expect: 2.0 s, a slanted line at the clip's end.

### T7 Save

1. File > Save Project As..., name `trip`, choose the folder, Save. Expect: toast "Project saved", trip.sedit in the folder.

### T8 Export

1. Click Export in the page switcher. Expect: Export pane, File row, blue Export... button.
2. Click the name in the File row, Select All, type `trip-final`. Expect: trip-final beside .mp4.
3. For another format, scroll the pane to the section Video and set ITS Format, not the one under Project. Expect: the text after the name changes.
4. Click Export.... Expect: save panel with trip-final. Choose the folder, Save.
5. Watch Rendering or Jobs. Expect: percent, elapsed, ETA.
6. Expect: "Export finished in ..." at the lower right for 10 s; click Open Folder. Expect: Finder with trip-final.mp4.
7. Missed the toast: tick Recent in Jobs within 60 s. Expect: a tick beside "Export - trip-final.mp4".
8. Checker, outside the app: `ffprobe` shows one h264 or hevc video stream, one audio stream, and the timeline's length to within a frame or two.

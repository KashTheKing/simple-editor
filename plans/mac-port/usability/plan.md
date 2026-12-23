
# Skydive usability: one plan from four audits

Merged from `entry.md` (E), `hover-state.md` (HS), `keyboard-undo.md` (K) and `flows.md` (B / S / P), all in this folder.
Repo: branch feat/mac-port at 6b5eba8. Paths are under `src/`. Every line below was read again in
the source for this plan; "run" means an audit also saw it in the running app. Nothing was edited or built.

Rules that shaped it: only add; existing shortcuts, drags and test-pinned behaviour stay; labels are names, explanations are
tooltips; no dependency. The app has no headless `App` (see `ui/app/actions.rs:1048`), so app-level logic goes in a pure fn or
an `egui::Context` fn that a test can drive; pane behaviour is tested with real pointer / key events in the pane harnesses.

Start this after the native branches are merged: `mac/input` already changes `hotkeys.rs`, `ui/tools.rs`, `ui/library.rs`,
`ui/preview.rs`, `ui/app/menus.rs`, `ui/palette.rs` and 45 more, `mac/window` will change `ui/titlebar.rs`.

## 1. Severity after checking

Blocker = a normal step silently gives a wrong result or damages the edit, or the outcome is nowhere on screen.

| finding | from | verdict | why |
|---|---|---|---|
| Timecode box opens unselected; typing appends, Enter silently does nothing | E2, S4 | **blocker** | `ui/preview.rs:718-739`: plain TextEdit, `parse_timecode` None is dropped. Every exact route starts here. Run. |
| Typing after Add Text fires shortcuts (trims, Out, tool, play) | B1, K23 | **blocker** | `ui/app/actions.rs:216`, `:679` set a selection, no focus. Run. |
| A click on the volume line sets the volume | B2 | **blocker** | `ui/timeline/mod.rs:1371` `Sense::drag()`, and `gestures.rs:706` writes the pointer's height on the first frame. Same shape on the fade handles (`mod.rs:1424`). Run. |
| Q / W with the playhead on the wrong side shrinks the clip to nothing; linked sound is not trimmed | B3, K14 | **blocker** | `clip.rs:683`, `:697` clamp to MIN_CLIP; `trim_actions.rs:80` passes one clip. Run. |
| A stale "Undo" toast button undoes an older edit | B5, K29 | **blocker** | `ui/app/feedback.rs:172` pushes a plain Undo for up to 10 s, whatever happened since. Run. |
| Export result: done, failed and cancelled look the same after 10-12 s | HS-01, S8 | **blocker** | `ui/app/render_pane.rs:28`; `last_done` / `last_error` exist and are never drawn. |
| Each typed digit is its own undo step | K1, E4, K15 | **blocker** | `ui/mod.rs:114`. Undo lands on a number nobody typed. Run. |
| No start / end / duration / source-in field | E1, S12 | slow, first in value | Exact detours exist once the timecode box works, but the length can only be read to 0.1 s. |
| Unticked checkbox almost invisible (1.07:1) | HS-02, S11 | slow | The label is still readable; two-line fix, so do it early. |
| Empty project zoomed to 1 s | B4 | slow | Zoom to Fit is on screen and works. |
| Tab reaches minimise / close first; Tab kills every shortcut | K2, K3 | slow | Only after Tab; Esc or a click recovers. |
| Typed 29.97 timecode lands a frame off | E3 | slow | `ui/mod.rs:823` counts rounded frames, `:858` real seconds. One line. |

## 2. Step 0: shared seams (one agent, first, on its own)

About 200 lines. Everything the areas share, so that they never touch the same file at the same time. Areas start from it.

| id | where | add | test |
|---|---|---|---|
| 0.1 | `ui/mod.rs:114` `edit_start` | One undo per typed value. A change while a text box has focus counts as a start only the first time in that visit: remember (focused id, `r.id`) in temp data, forget it when the focused id was not focused last frame (`Memory::had_focus_last_frame`) or nothing is. Anything else (drag, click, checkbox, arrow key on a slider) as today. Keyed on the FOCUSED id, so a Slider's inner number box is covered too. `note_text` stays as it is (pinned by `name_edit_pushes_one_undo_per_visit`). | `typed_number_is_one_undo`: click a DragValue, type 1, 5, 0, Enter: 1. Second visit: 2. Slider number box: 1. Checkbox toggled twice by Space with focus: 2. |
| 0.2 | `ui/mod.rs` | `num(ui, &mut v, dv)`: adds a DragValue with `.update_while_editing(false)`, and clears `Flags::CHANGED` (`egui::response::Flags`, public) when the value did not change. Needed: egui returns the TextEdit's response, so `changed()` is true on every keystroke even with the option off. Enter, Tab and click-away commit; Esc keeps the old value; drags stay live. | `esc_cancels_a_typed_number`: type 999, Esc: value and undo count unchanged, `changed()` never true. |
| 0.3 | `ui/mod.rs` | `time_field(ui, &mut t, fps, range)`: `num` with `timecode` as formatter and `parse_timecode(s, fps, current)` as parser, box 92 pt. THE time field: hh:mm:ss:ff, mm:ss, seconds, `+N` / `-N` frames from the current value, `+1.5s`. Tooltip: the forms (text of `preview.rs:730`). | `time_field_takes_every_form`: type `00:00:05:00`, `+10`, `1:30`, `junk`: value, then unchanged for junk. |
| 0.4 | `ui/mod.rs:858` | `[h,m,s,f]` arm: `((h*3600 + m*60 + s) * fps.round() + f) / fps`. Other forms stay real time. | `timecode_round_trips_at_ntsc_rates` for 23.976, 29.97, 59.94 up to 1 h. |
| 0.5 | `ui/mod.rs` + gates | `typing(ctx)`: something is focused and it is not a plain button. Plain button = `ctx.read_response(id)` senses click and not drag (not drawn yet, a text box, a DragValue, the shortcut-capture label: all count as typing). Use it instead of `ctx.wants_keyboard_input()` at `hotkeys.rs:629`, `ui/tools.rs:920,1161`, `ui/app/mod.rs:1859,1984`, `palette_ctl.rs:65,73,79`, `os_paste.rs:112`, `media_sync.rs:210,230`, `animator_ctl.rs:72`, `beats_ctl.rs:24`, `ui/timeline/mod.rs:1991,2010`, `ui/animator.rs:273,2597`, `nodes.rs:542`, `beat_aligner.rs:684`, `list_rows.rs:270`. While a button is focused, `poll_pass` leaves bare Space, Enter and arrows to it. | `shortcuts_work_after_tab`: focus a button, press I: MarkIn; press Space: no action, the button clicks. `rebind_capture_stays_quiet`: focus a label as `settings_ui/hotkeys.rs:154` does: poll is empty. |
| 0.6 | `ui/mod.rs`, `settings.rs`, `ui/app/mod.rs:1023`, `ui/app/tools_commands.rs:379` | THE "always show" rule: `Settings.keep_controls: bool` (default off), mirrored to an atomic read by `ui::always_show()`, set beside `set_time_format`. Off = exactly today. | default off; round trip in settings. |
| 0.7 | `ui/tools.rs:1371` | `named_button(ui, pal, id, glyph, name, tip, active)`: `icon_button`, plus `name` after the glyph when `always_show()`. | text painted only when on. |
| 0.8 | `ui/mod.rs` | `focus_new_text()` / `take_focus_new_text()`: one-shot (thread local, as `KEY_SEEK`), dropped after two frames so it can never steal focus later. `esc_closes(ctx, &mut open)`: Esc with nothing focused and no popup open closes it and eats the key. | both, on a bare context. |
| 0.9 | `hotkeys.rs` (own marker line, `group()` arm) | THE command set, three Actions, unbound: `MoveEarlier` "Move Earlier", `MoveLater` "Move Later" (group Clip), `AddToTimeline` "Add to Timeline" (group Media). `ui.action` covers them. Rename `Save` (`:55`) to "Save", `:142` "Movie Mode", `:186` "Keyboard Shortcuts", `:258` "Render Selection", `:259` "Render in Place"; also the two literal "Movie Mode (pre-render)" rows (`preview.rs:1209`, `menus.rs:450`). Ids stay. | existing table tests; regenerate `website/docs/shortcuts.md` with `--dump-hotkeys`. |

## 3. Areas (parallel after step 0, no shared file)

### Area A: typed values

Owns: `ui/mod.rs` (after step 0), `ui/inspector.rs`, `inspector_audio.rs`, `inspector_text.rs`, `inspector_footage.rs`, `ui/preview.rs`,
`ui/export_ui.rs`, `zones_ui.rs`, `markers_ui.rs`, `subtitles_ui.rs`, `effects_ui.rs`, `animator.rs`, `curves.rs`, `time_remap_ui.rs`,
`beat_aligner.rs`, `bgremove_ui.rs`, `nodes.rs`, `retime.rs`.

| id | sev | file:line | add | test |
|---|---|---|---|---|
| A1 (E2, S4) | blocker | `ui/preview.rs:718` | When the box opens: fixed id, focus, all text selected (`CCursorRange::two(0, len)` in the TextEdit state, as `palette.rs:892`). Enter and Tab commit. Text that does not parse keeps the box open with a `warn_fg_color` outline. The Source monitor gets it through `media_bar.rs:212`. | preview harness: click the time, type `00:00:05:00`, Enter: seek = 5.0. Type `abc`, Enter: no seek, box still open. Esc: closed. |
| A2 (B1, K23) | blocker | `ui/inspector_text.rs:223`, `:232` | If `take_focus_new_text()`: focus the "Text" box, select its text. Esc leaves it (egui). Area C sends the flag. | inspector harness: set the flag, one frame, type "Hello": clip text is "Hello", not "TextHello"; `Hotkeys::poll` empty meanwhile. |
| A3 (K1, E4, K15) | blocker | `ui/mod.rs:293` (`prop_row`), `inspector_text.rs:144` (`anim_value`), `inspector_audio.rs:218` (Speed), inline copies `animator.rs:4666,4723,4736,4799,4809,4994,4996,5004,5026`, `beat_aligner.rs:231,266`, `bgremove_ui.rs:69`, `time_remap_ui.rs:225,238`, `nodes.rs:380,437,828` | Rows use `num`; the inline copies call `edit_start`. Keep nodes' "one step per visit". | Position X: type 150, Enter: 1 undo, value 150. Speed: type 200: `set_speed` never sees 2 or 20. |
| A4 (E1, S12, E10) | slow, top value | `ui/inspector.rs:1101`, before the Transform fold | Section **"Timing"** (`section`, id `timing`, open) for one selected clip, rows `Start`, `End`, `Duration`, `Source In`, `Track`. All `time_field`s in `ui.push_id(clip.id)`. Start: test `locked_of`, then `move_clips(expand_links, dt, 0, None)`. End / Duration: `trim_edges` over the linked clips with the same edge (rule at `timeline/gestures.rs:336`); if the edges end up apart, restore and refuse. Source In: `slip` over `expand_links`; hidden for stills, freeze, reversed and time-mapped clips. Track: combo of the tracks of that kind, `move_clips(.., 0, dtrack, Some(kind))`. Refused: "No room" under the row in `warn_fg_color`, sentence in its tooltip. The grey line shows the length as a timecode too. Not `trim_clip` (`trim.rs:38`): it checks neither neighbours nor locks. | inspector harness: linked A/V pair, type Start `00:00:02:00`: both at 2.0, 1 undo. Duration `00:00:01:00`: both 1.0. Start onto a neighbour: nothing moves, 0 undo, "No room" drawn. Locked track: same. |
| A5 (E7, E11) | slow | `ui/inspector.rs:657`; `ui/export_ui.rs:1196` | Project form rows `In` and `Out`: `time_field` with an x to clear, a weak "Set" button at the playhead when unset; In never past Out (rule of `preview_pane.rs:289`). Export: when a range exists, the "Export In/Out range only" checkbox sits above the Advanced fold with `00:00:02:00 - 00:00:05:00` beside it (a hyphen: `no_em_dash_in_export_ui_text`) as weak text (otherwise it stays in Advanced, disabled, as now). | type In: `in_point`, 1 undo; In past Out clamps. Export: `ranged_project`, Advanced closed: both timecodes painted, a click sets `state.range`. |
| A6 (E8, E18, E19) | slow | `markers_ui.rs:650`, `:656`; `subtitles_ui.rs:348`, `:361`; `effects_ui.rs:325`, `:337`; `animator.rs:3870`; `time_remap_ui.rs:237`; `zones_ui.rs:80`, `:89` | All use `time_field`. The marker's length row is always there, labelled "Length" (today only once above 0, named "+"). Effect "for": 0 keeps meaning "to the end". | one per pane: type `00:00:01:15`, Enter: 1.5 s at 30 fps, 1 undo. |
| A7 (E5) | slow | `inspector_audio.rs:253` | `set_speed` false: show `retime::NO_ROOM` under Speed, as the Retime window does. | clip with a neighbour, type 50: speed 100, sentence painted. |
| A8 (E6) | slow | `ui/mod.rs:204`, `:239`, `key_button_at`, `key_reset_at` | `Sense::CLICK` (not focusable) for the arrows, key, reset and name: Tab goes value to value. All stay in the value's right-click menu. | Tab from Position X, type 5, Enter: Position Y = 5. |
| A9 (K24) | polish | `retime.rs:150` | `esc_closes`; Enter applies. | headless. |

### Area B: timeline

Owns: `ui/timeline/**`, `ui/app/trim_actions.rs`, `ui/app/timeline_pane.rs`, `ui/app/drops.rs`, `model/ops/**` (no new `Project` fn planned).

| id | sev | file:line | add | test |
|---|---|---|---|---|
| B1 (B2) | blocker | `ui/timeline/mod.rs:1371`, `:1424` | Volume line and fade handles: `Sense::click_and_drag()`. `clicked()` selects the clip (`click = Some(clip.id)`), the gesture starts only from `drag_started_by` past egui's threshold; forward `secondary_clicked` and `clip_menu` as the edges do (`:1409`). | click on the line: selected, gain unchanged, 0 undo. Click on a fade handle: `fade_in` 0. Right-click on both: menu. `headless_volume_line_drag_*` stay green. |
| B2 (B3, K14) | blocker | `trim_actions.rs:70`, `:57`, `:166` | Q / W refuse only when the playhead is on the wrong side (Start: at or after the end; End: at or before the start), toast "The playhead is outside the clip". Extending outwards keeps working. Run over the linked clips sharing the edge, in the same `commit`, when Linked Selection is on; same for `[` `]` and E with a one-sided edit point. All-or-nothing. | pure fn on a `Project`: playhead past the end + Start: unchanged. Inside: V and A both trimmed, equal extents. Locked A: neither moves. |
| B3 (E9, K12, K13) | slow | row loop `ui/timeline/mod.rs:945`; `trim_actions.rs:57,82,92,197` | Draw `state.edit_point`: a 3 pt accent bracket at `x_at(t)`, `[`, `]` or both by `side`. Refused keys toast: "Select an edit point first", "No room to move", "No In point", "No keyframe there". Toast at the point of refusal, not in `App::enabled`: that guard runs before `ACT_HANDLERS`, which reuse some of these keys. | `h.state.edit_point = Some(..)`: accent lines at `x_at(2.0)`; none without. |
| B4 (HS-04, S10) | slow | `ui/timeline/mod.rs:1248`, `:987` | Selected: also a 1 pt `pal.text` stroke just inside the accent. | stroke present only for the selected clip, tiny clips too. |
| B5 (HS-05) | slow | `ui/timeline/mod.rs:965`, `paint.rs:506` | Dimmed clip: filmstrip tint `gamma_multiply(0.4)`. `!clip.enabled`: `Glyph::EyeOff` before the name, as the Sequence badge (`:1058`). | badge for a disabled clip, not for a hidden track. |
| B6 (S3) | slow | `trim_actions.rs` (new arms), `ui/timeline/menus.rs:259`, `gestures.rs:527` | `MoveEarlier` / `MoveLater`: the clip (with links) swaps with its neighbour on the track; existing ops inside one `commit`; toast "Nothing to swap with". Rows after Duplicate. A body drop that ended where it began because it was blocked toasts "No room there" (new field on `TimelineResponse`). | A(8 s) B(6 s): Move Later on A: B 0-6, A 6-14, sound follows, 1 undo. |
| B7 (B4) | slow | `ui/timeline/mod.rs:287` | `zoom_to_fit(d)`: 30 s when `d` is 0. When the first clips land in a timeline that was drawn empty and end off screen, fit once (at least 30 s). | empty, then an 8 s clip: `x_at(8)` inside the lanes. 90 s clip: fits. |
| B8 (HS-06, HS-08, K18, HS-10) | slow | `ui/timeline/header.rs:60`, `:92`, `:158`; `paint.rs:58`; `timeline_pane.rs:30` | With `always_show()`: Solo at rest (the pin `solo_shows_on_hover_or_while_on` holds with it off), toolbar buttons through `named_button` (names drop first when narrow). Ripple / Magnetic on: letter chips "R" / "M" with the full name as tooltip, always. Rename: Esc leaves the field (`library::inline_edit` order). `toggle_button`: accent stroke on `has_focus()`. | each on the harness. |
| B9 (K6 half, K25) | slow | `gestures.rs:159`; `ui/timeline/mod.rs:2356`; `drops.rs:122,129`; `timeline_pane.rs:241` | Names for the `""` gestures and Acts ("Trim", "Move clips", "Fade", "Volume", "Split", ...). Dropping a file that is already in the Library pushes "Place media": today it has no step at all, `import_files` pushes only for new files. | labels non-empty for every edit gesture; pure helper for "did the import push". |

### Area C: keys, undo and dialogs

Owns: `hotkeys.rs` (after step 0), `ui/menu.rs`, `ui/confirm.rs`, `history_ui.rs`, `palette.rs`, `tasks.rs`, `ui/library.rs`, `find_ui.rs`,
`paste_ui.rs`, `music_ui.rs`, `cheatsheet.rs`, `import_ui.rs`, `io_ui.rs`, `ui/settings_ui/mod.rs`, and in `ui/app/`: `actions.rs`, `mod.rs`,
`menus.rs`, `feedback.rs`, `palette_ctl.rs`, `panes.rs`, `media_sync.rs`, `layout_ctl.rs`, `library_pane.rs`, `windows.rs`, `recovery.rs`, `tests.rs`.

| id | sev | file:line | add | test |
|---|---|---|---|---|
| C1 (B1) | blocker | `ui/app/actions.rs:216`, `:679` | `crate::ui::focus_new_text()` after both adds, only while the Inspector is on screen. Behaviour note: keys go to the title until Esc, as in other editors. | source scan of both arms (this file's own style) + A2. |
| C2 (B5, K29) | blocker | `ui/app/feedback.rs:127`, `:189` | A toast with `Action::Undo` remembers the top undo entry (`json.key()`, `at`) when first drawn, and goes as soon as the top entry differs (undo, redo, any edit, another project). | pure fn `undo_toast_stale(mark, top)`; entry pushed, popped, replaced at the 200 cap. |
| C3 (K7, HS-12, S13, K6) | slow | `ui/app/menus.rs:297`; `history_ui.rs:119-150`; `actions.rs:6`, `:46` | One name source: move History's `label_of` + cache into `history_ui::label_for(..)`, used by the panel, the Edit menu ("Undo Trim start", built only while the menu is open) and one reused toast after Undo / Redo ("Undid Trim start"). An Action that pushed an unlabelled entry gets its own name: compare the top entry before and after in `act()`. Keep the source text that `actions.rs:1057`, `app/tests.rs:610` and `tools_registry_tests.rs:510` scan. | `label_for` on a stack; menu row text through `item_as`. |
| C4 (K5, S14, HS-20) | slow | `ui/confirm.rs:120`; `ui/app/mod.rs:1858` | Esc = Cancel / No, in every kind. "Unsaved changes": Save drawn filled, Enter = Save. The filled button is the one Enter runs, so Yes / No questions have none. Shortcuts pause only under "Unsaved changes"; the others stay non-blocking, as designed. | `pick(ctx, kind)` as an `egui::Context` fn: Esc, Enter per kind. |
| C5 (K10, K11) | slow | `ui/app/palette_ctl.rs:101`; `ui/tasks.rs:94` | Plain text also lists the best 6 Actions under "Commands", after the go-to rows. Tasks match on their words or label text, not fuzzily (clip "Outro" gave "Export for YouTube" first). Footer hint `:` "tools". First field of a tool form is focused. | "trim": Trim rows, no "Nothing found". "Outro": the clip first. `each_forum_phrase_reaches_its_action_first` stays green. |
| C6 (K9, K27) | slow | `ui/app/actions.rs:46` | Undo skips entries equal to the project as it is (entering a name field leaves one). Not "snapshot at the first change": a test pins the snapshot on focus. | pure fn `skip_unchanged(&mut undo, current_json)`; stops at `LAYOUT_STEP`. |
| C7 (HS-03, S5) | slow | `ui/app/menus.rs:172` | Project name, and a dot while unsaved, right of the page switcher; truncated, gone when there is no room; tooltip: path, "Unsaved changes". | pure layout fn: rect empty at 1024, name at 1600. |
| C8 (HS-13, K12) | slow | `ui/app/menus.rs:28`; `actions.rs:139`, `:225`, `:233`, `:242` | `acts_if(ui, on, "Select a clip first", ..)` passed to `on_disabled_hover_text`. Link, Enable, Nudge and Duplicate with nothing selected toast it; a refused nudge toasts "No room to move". | disabled row with the pointer on it paints the reason. |
| C9 (S2, K16) | slow | `ui/library.rs:258`, `:345`, header row `:1814`; `ui/app/menus.rs:308` | Button "Add to Timeline" in the Library while something is selected (text button, own row when narrow) and rows in Clip: Add to Timeline, Move Earlier, Move Later. Same path as Enter. Delete over the Library is taken only when a row is selected; else it reaches the timeline. | library harness: select, click the button: `add_to_timeline = [id]`. Delete with no selection: key still in the input. |
| C10 (K19, K24, K31) | slow | `ui/app/layout_ctl.rs:538`; `ui/music_ui.rs:203`; `windows.rs:9,50`; `paste_ui.rs:30`; `cheatsheet.rs:167`; `import_ui.rs:27`; `io_ui.rs:41,373`; `settings_ui/mod.rs:167`; `recovery.rs:299`; `find_ui.rs:103` | New / Rename Page and playlist: read `lost_focus()` before `request_focus()`, so Enter works. `esc_closes` on the rest. Find: Up / Down as the palette. | name dialog: type, Enter: created. Cheat sheet: Esc: closed. |
| C11 | slow | `ui/app/menus.rs` Window menu | Row "Keep Controls Visible" (`menu::check`) for step 0.6. | - |

### Area D: what the screen shows

Owns: `theme.rs`, `ui/tools.rs` and `settings.rs` (after step 0), `ui/titlebar.rs`, `ui/layout.rs`, `ui/autohide.rs`, `ui/media_bar.rs`, `ui/source_ui.rs`,
`ui/jobs_ui.rs`, `ui/onboarding.rs`, `ui/settings_ui/appearance.rs`, `player/**`, `media/proxy.rs`, and in `ui/app/`: `render_pane.rs`, `export_fix.rs`,
`files.rs`, `jobs_pane.rs`, `jobs.rs`, `gpu.rs`, `whatsnew.rs`, `boot.rs`, `quick_export.rs`, `recorder_pane.rs`. Also `plans/mac-port/skydive-tests.md`.

| id | sev | file:line | add | test |
|---|---|---|---|---|
| D1 (HS-01, S8, HS-21, S17) | blocker | `render_pane.rs:25`; `export_fix.rs:30,51,80`; `files.rs:532-591`; `jobs_pane.rs` | `ExportFix.outcome: Option<Outcome { file, state: Done / Failed / Cancelled, sentence, fix }>`, written once per export in `finish_export`. One `outcome_row` drawn by the idle Rendering pane and at the top of Jobs, until the next export: glyph + "Done", file name, path as tooltip, buttons Play, Open Folder, or the fix button (`PlayLastExport`, `contextmenu::reveal`, `ExportRetrySoftware`, `ExportFindProblem`). The toast names the file. Rendering does not come forward when Jobs is already on screen. The 60 s Recent log stays (pinned). | `body(ui, None, 0, Some(&outcome))` for the three states: text and buttons; a click returns the right `Asked`. No idle repaint. |
| D2 (HS-02, S11) | slow | `theme.rs:268` | `widgets.inactive.bg_fill` = a tone clearly off the panel (`lighten(header, 0.25)`, darker on light themes); `weak_bg_fill` (buttons) untouched. Look at `html_ui.rs:318`, `screens.rs:175`, `settings_ui/hotkeys.rs:315,339` in a render. | every built-in theme: contrast of `bg_fill` on the panel at least 2:1. |
| D3 (HS-09, HS-16, HS-22, HS-11) | slow | `ui/autohide.rs:110`; `ui/tools.rs` rail; `titlebar.rs:69`; `media_bar.rs:280-342`; `source_ui.rs:297`; `player/chrome.rs:119`; `layout.rs:1477`; `appearance.rs` | Settings ▸ Appearance ▸ "Keep controls visible" (tooltip: icon buttons show their names; the player and full-screen bars stay up). With it on: `want \|= always_show()` in `autohide::step` (covers player and full-screen Preview), names on the rail, top bar, transport and Source bar ("Insert", "Overwrite"), 1 pt outline on the pane that has the keys. Same tick in the player's right-click menu. | `step` with the flag: shown after 10 s idle and pointer outside; off: today's tests. Names painted only when on; bars do not overflow at 1280. |
| D4 (K2, K4, HS-10) | slow | `titlebar.rs:20`, `:98`; `tools.rs:1371`; `titlebar.rs:79`; `player/chrome.rs:119` | Caption buttons and drag bar out of the Tab order (`Sense::CLICK`, `CLICK \| DRAG`). Focused hand-drawn buttons get a 1.5 pt accent stroke. | titlebar harness: Tab, Enter: no viewport command, focus on File. Stroke with focus only. |
| D5 (HS-07) | slow | `layout.rs:1683` | The timeline tab's x at rest at 0.6, as the "+" beside it. Its click area is live today while invisible. | x painted without the pointer; none on Main. |
| D6 (HS-15) | slow | `jobs.rs:379`, `:427`; `media/proxy.rs:83` | Failed proxies are remembered for the session, skipped, and toasted once; badge "proxy failed". No ffmpeg: one toast, no "queued" badge. | pure: `pick_next_proxy` skips failed ones. |
| D7 (S9, P1) | slow | `whatsnew.rs:16`; `onboarding.rs`; `gpu.rs:70` | No What's New when `last_seen_version` is empty. No Explorer box on macOS. The GPU toast only when the GPU name changed or it failed. | pure `should_show(last, current)`. |
| D8 | - | `plans/mac-port/skydive-tests.md` | The draft in `flows.md` T1-T8, rewritten for the new route. Step 1: Settings ▸ Appearance ▸ Keep controls visible. | - |

## 4. Order by value

1. Step 0. 2. The seven blockers: A1, A2 + C1, A3, B1, B2, C2, D1. 3. A4, D2, C7, B4, A5, C3, B7. 4. A6, C5, C9, B3, B6, D3, D4, C4.
5. The rest. A, B, C, D run in parallel; inside each, top to bottom.

Verify each area: `cargo test <module>`, then a `--screenshot` render of Edit and Export at 1280x800 looked at by eye; once at the
end the full suite, `--selftest`, and the T1-T8 flow driven headless.

## 5. Dropped, and why

| item | why |
|---|---|
| K9 as written (snapshot at the first change) | `name_edit_pushes_one_undo_per_visit` pins the snapshot on focus. C6 fixes what the user sees. |
| K26 (undo for track lock / ripple / magnetic) | `header_lock_ripple_toggle_zero_undo_and_hatch` pins no undo. |
| K17 (Backspace over Curves / Nodes / Subtitles) | `backspace_is_delete_except_over_panes_that_own_delete` pins it; `mac/input` already gives those panes the Mac delete key. |
| K16 second half (Library Delete by last click, not hover) | Hover decides who gets the keys, by design (`hotkeys.rs:621`). D3's outline shows it. |
| HS-06 as "always show Solo" | `solo_shows_on_hover_or_while_on`. Now behind the setting (B8). |
| S6 (turn ".mp4" into a format list) | `output_bar_labels_are_not_interactive` pins that text. The test steps say "Format, under Video". |
| S7 "Export Now" | Quick Export (Ctrl+M) already re-exports without a panel; Return accepts the panel. One more button for one step. |
| S1 (click with the Text tool adds text) | A click there selects the clip below today; Add Text Clip + C1 covers it. |
| K20, K22, most of K21 (select next / above, fades, keyframe, move to playhead) | Skydive has a mouse; the Timing, Fade and key fields and the fixed palette do the same. Three Actions instead of twelve. |
| E12 (timeline key menu, Time in Curves) | The timeline draws no keys: `key_hits` is always empty (`timeline/mod.rs:854`). The Animator's Set Keyframe has both; it gets `time_field` (A6). |
| E13 `clip_ids`, E14, E15, E16, E20, HS-17, HS-18, HS-19, K28, K30, P3-P6, P8 | No step of the main flows needs them. |
| S18 (wider edges), HS-14 (x on toasts) | Would change what a press near an edge does; the fields replace it. C2 removes the harmful toast; add the x only if Skydive still gets stuck. |
| S16 (`explorer` on macOS) | Port gap, not usability: `quick_export::open_in_player` already has its Mac twin. Hand to the native merge: `feedback.rs:165`, `library.rs:2717,3412`, `files.rs:231`, `recorder_pane.rs:55`, `styles_ctl.rs:127`, `gallery_mine.rs:621`, `html_ctl.rs:742`, `settings_ui/{general:608,social:374,stock:79}`, `engine/skills.rs:345`, and the four "Reveal in Explorer" labels (`library.rs:4890` checks the text). |

## 6. Already works: do not rebuild

- Number fields: one click selects all, plain typing, Enter shows the result (egui DragValue).
- `parse_timecode` (`ui/mod.rs:842`) and the zone form (`zones_ui.rs:80`): the pattern `time_field` lifts.
- `prop_row` / `prop_field_val` (`ui/mod.rs:295`, `:335`): aligned, named value boxes, readable at 1280.
- Time, then command: Split, I / O, M, Paste land exactly on a typed playhead.
- `trim_actions::commit` (`:44`): one named step, nothing pushed when refused. Timeline drags: one step on release, Esc cancels.
- Menus: words, shortcuts, ticks; they stay open and on screen at 1280x800 (`ui/menu.rs`). Guards with a toasted reason (`App::enabled` + `act()`).
- Clear selected states on pages, tabs, tools, toggles (`layout_ctl.rs:575`, `tools.rs:1383`, `layout.rs:1617`); fade handles and volume line always drawn.
- Inspector header names the selected clip; transitions have Kind, Duration, Ease, and Move To (`timeline/menus.rs:91`).
- Export progress: percent, ETA, Cancel in Rendering and Jobs, count on the Jobs button.
- Empty Library has Import media... / Import folder...; Home rows have Open, Rename, Open Folder.
- Library right-click: Add at playhead, Append, Insert, Overwrite (`library.rs:258`).
- Speed / Retime says why it refuses (`retime.rs:73`). Animator Set Keyframe takes value and time (`animator.rs:3857`).
- Palette with `>`; F1 list; History panel; 200 undo steps.

## 7. Not checked

Real desktop input, native panels, macOS key names, icons in the final font. A4, A6, B6, C9 and D6 are designed from source, not tried.
C1 changes where keys go after Add Text: intended, but a person used to pressing Space right after Shift+T will notice it.

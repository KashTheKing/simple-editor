
# Keyboard and undo (Skydive audit)

How checked: source reading, plus the real debug app (window kept behind, click-through) driven through its in-app
`ui.input` events and `history.list`, 1512x831 pt. "Run" = seen in that run. "Source" = read only.
Shots: `ux/keyboard-undo-*.png`; driver scripts: `ux/keyboard-undo-work/*.py`. Paths below are under `src/`.

## Findings

| id | file:line | what a screenshot shows today | why it blocks or slows Skydive | severity | smallest additive fix |
|---|---|---|---|---|---|
| K1 | ui/mod.rs:114 (`edit_start`), :127 (`Gesture::note`); same rule copied inline in animator.rs:4666,4723,4736,4799,4809,4994,4996,5026, beat_aligner.rs:231,266, bgremove_ui.rs:69, time_remap_ui.rs:225,238, nodes.rs:828 | Type 150 in Position X, Enter: History has 3 new rows. One Undo leaves "15" in the field (run). Size "120" = 3 steps too (run) | Typing a number is the main exact-entry way. Undo then stops at a value nobody asked for | blocker | In `edit_start`: while the widget has focus, return true only for the first change since it gained focus (one temp flag per `r.id`). Make the inline copies call `edit_start`. Test: type 3 digits = 1 undo |
| K2 | ui/app/menus.rs:152 calls ui/titlebar.rs:29 `caption_buttons` before the menus | Tab, Tab, Enter minimises the window (run: "the window is minimised"). Tab 1 is the drag bar, 2 minimise, 3 maximise, 4 close, 5 File | The first Tab stops are the window buttons, and nothing shows the focus is there. The app vanishes from the screenshot | blocker | Keep the caption buttons and drag bar out of the focus order: `Sense::CLICK` (not focusable) for `caption_button`, `Sense::CLICK \| Sense::DRAG` for `drag_area` |
| K3 | hotkeys.rs:629, ui/app/mod.rs:1859, ui/tools.rs:919 (`wants_keyboard_input()` = any widget focused, egui context.rs:2789) | After one Tab, Right / Space / S do nothing; Esc or a click brings them back (run) | A focused button is treated like a text field. Every shortcut is dead, with no sign | blocker | One helper "typing" = focused widget is a text field (`egui::TextEdit::load_state(ctx, id).is_some()`), used by the hotkey polls. Leave Space / Enter / arrows / Tab to the focused widget. DragValue shares its id with its TextEdit, so it still counts as typing |
| K4 | ui/tools.rs:1371 `icon_button`, ui/titlebar.rs:96 `caption_button`, :79 `toggle_fill`, ui/mod.rs `key_buttons` step | These custom buttons draw only `hovered()` / active; none reads `has_focus()` (source). Standard egui buttons do show focus | Tab order cannot be followed on the icon rows | slow | In those painters: `if r.has_focus()` stroke the rect with the accent |
| K5 | ui/confirm.rs:103 `draw`, buttons :130-150 | "Unsaved changes" stays up after Enter and after Esc (run). Arrow keys still move the playhead under it (run) | Standard dialog keys fail, so it looks stuck; other keys edit the project behind it | slow | In `draw`, for the last pending item: Esc = cancel (No for the Yes / No kind), Enter = first button (not for "Discard" or destructive bodies: focus the first button instead). Consume both keys. Draw the default button filled. `windows()` runs after the hotkey poll, so skip the poll while `confirm_active` is not empty |
| K6 | ui/history_ui.rs:119 + ui/app/mod.rs:818 `describe_change`; unlabelled pushes: ui/app/actions.rs (about 30), panes.rs, timeline/mod.rs:2359, gestures.rs:159 (move, trim, fade, volume, keys = "") | History reads "Project edited, Project edited, Added 2 clips (a split)" (run) | What an undo will do is not readable | slow | Pass labels where the action is known: `push_undo_labeled(.., a.label())` in `actions.rs`; fill the `""` arms of `Gesture::label` ("Trim", "Move clips", "Fade", "Volume"). `describe_change`: compare clip start / duration, text and keys before falling back |
| K7 | ui/app/menus.rs:297, hotkeys.rs:67 | Edit menu shows plain "Undo" and "Redo" (run). Ctrl+Z shows no message | No screen says what is about to be undone or what just was | slow | In `edit_menu`: `menu::action_item_as(ui, Undo, "Undo Trim start")` from the top entry's label (when empty, `describe_change` once, cached like `HistoryState.labels`). After Undo / Redo: `toast("Undid Trim start")` |
| K8 | ui/history_ui.rs:184-217 | Rows are plain text. A left click does nothing; Restore is only in the right-click menu. Redo steps and the current state are not listed (source). Pane is under Window > More | The visible undo list cannot be used the obvious way | slow | First row "Now"; a double-click or a small Restore button per row sets `resp.restore`. List `redo` above it, dimmed |
| K9 | ui/mod.rs:133 `note_text`; ui/inspector.rs:490; planner.rs:521,532,591,698,706; markers_ui.rs:644,715; library.rs:2118,2127; moodboard_ui.rs:122; nodes.rs:380,405,437 | Click the project Name, press Esc: a "Project edited" row appears (run) | Only entering a text field adds an empty undo step and clears Redo. The next Undo seems to do nothing | slow | Same helper as K1: start at the first change after focus, not on focus. subtitles_ui.rs:370 already does this |
| K10 | ui/palette.rs:44 `mode`, ui/app/palette_ctl.rs:101 `palette_rows` | Ctrl+K, "trim": "Nothing found". ">trim" lists 8 commands (run) | Skydive types the command name, reads "Nothing found" and gives up | slow | In the plain-text mode, append the best 6 Action rows from `palette::rows` under a "Commands" heading (`Row.group`) |
| K11 | ui/tasks.rs:94 `score` (fuzzy fallback `q.len() >= 3`), ui/app/palette_ctl.rs:107 (tasks first) | Ctrl+K, "Outro": first row is "Export for YouTube or TikTok", the clip Outro is third. Enter switched to the Export page (run) | Typing a clip's exact name runs something else | slow | Drop the fuzzy fallback for task rows, or put task rows after go-to rows whose label starts with the query |
| K12 | ui/app/trim_actions.rs:57,70,82,92,166,197-207; ui/app/actions.rs:139 (Split), :225 (Link), :233 (Enable), :242 (Nudge) | Nothing at all: `[` or E with no edit point, Q / W with no clip, nudge into a neighbour or before 0, Alt+arrows with no key, Shift+I with no In, Ctrl+L with nothing selected (run for most) | Two equal screenshots: no way to tell a refused key from a lost key | slow | Extend `App::enabled_for2` (mod.rs:2738) with these guards. `act()` already toasts the reason, and menus and palette grey the row. For refusals (`commit` false, `move_clips` false) toast "No room to move" / "Nothing to trim there" |
| K13 | ui/timeline/mod.rs:160,1476 set `edit_point`; no code paints it | U selects an edit point (run: context says Left, 3.5 s, track 0); the picture does not change | Which cut and which side `[` `]` E will trim is invisible | slow | In the row loop, if `state.edit_point` is on this track draw a 3 px accent bracket at `x_at(t)`: `[`, `]` or both by `side` |
| K14 | model/ops/trim.rs:101 `ripple_trim` and :306 `extend_edit` take one clip; callers trim_actions.rs:57,70 | U then `]` trims V1 by a frame; its linked A1 clip keeps its length (run). The mouse trim takes linked clips with the same edge (gestures.rs:335) | Keyboard trims leave sound tails, unlike the drag | slow | In `trim_to_playhead` and `nudge_edit_point`, run the op for `p.linked(id)` clips sharing the edge (gestures' `same_edge` rule), in the same `commit`. Respect the Linked Selection setting |
| K15 | egui DragValue applies each keystroke; no `update_while_editing(false)` in src | Type 999 in Position X, Esc: 999 stays, the picture has moved (run) | Esc does not cancel a typed number, and each digit is applied live (speed 200 % passes through 2 %) | slow | In `prop_row` / `prop_value`: `.update_while_editing(false)`. That also gives one undo step per typed number (helps K1) and makes Esc cancel. Keep live update for drags (unaffected) |
| K16 | ui/app/media_sync.rs:210, ui/library.rs:341 `keyboard` | Clip selected, pointer resting over the Library, Delete: nothing happens (run). With a Library row selected it removes the asset instead (source) | Skydive's pointer stays where it last clicked. The same key means different things by hover | slow | Take Delete / Enter only when `nav_targets(state)` is not empty AND the last press was in the Library; otherwise leave the key for the timeline. Same "last pressed pane" test for the others in K17 |
| K17 | ui/app/mod.rs:1984 (Backspace swallowed over Curves / Nodes / Subtitles), curves.rs:1272,1290, nodes.rs:540, animator.rs:2595, beat_aligner.rs:678, layout_ctl.rs:64,74 (maximise / pin) | Delete, Backspace, Ctrl+C / V follow the hovered pane; Backspace over those three does nothing (source) | Same as K16. The Mac delete key is Backspace | slow | Swallow Backspace only when that pane has a selection; else let it through. Add a visible or menu row for what is hover-only |
| K18 | ui/timeline/header.rs:92 | Track rename: Esc does not leave the field, and every shortcut stays dead until Enter or a click elsewhere (run) | Focus trap; `request_focus()` runs every frame | slow | Use `library::inline_edit` (library.rs:1264), which handles Esc |
| K19 | ui/app/layout_ctl.rs:538 (New / Rename Page), ui/music_ui.rs:203 (Rename playlist) | Enter in the name field does nothing (source: `request_focus()` before `lost_focus()` makes it false for good; library.rs:1266 documents this) | Enter is ignored; only the button works | slow | Read `lost_focus()` first, or `inline_edit` |
| K20 | hotkeys.rs table; ui/app/trim_actions.rs:235 | Select Clips Under Playhead takes every track (run: 10, 13, 20). No command selects one clip, the next clip, or the clip on the track above | Without a click, only the palette by clip name can pick one clip | slow | New Actions Select Next / Previous Clip and Select Clip Above / Below (Ctrl+arrows are free in the table), over `all_clips` / `clips_at` / `row_order`; the playhead follows |
| K21 | hotkeys.rs table; model/ops/editing.rs:403 `move_clips(ids, dt, dtrack, kind)` | Clips move by keys only 1 or 10 frames in time. Changing track or going to the playhead needs a drag, or cut + paste | Large moves and track changes need a drag | slow | New Actions Move to Playhead (`dt = playhead - start`), Move to Track Above / Below (`dtrack` ±1). One `commit` each, rows in the Clip menu |
| K22 | hotkeys.rs table; ui/tasks.rs "Add a transition" | No command for a fade or a keyframe. Fades: corner drag or Inspector fields. Keys: click ◆. Only Previous / Next Keyframe exist | Cannot fade or key without small clicks | slow | Actions Fade In to Playhead / Fade Out from Playhead (set `fade_in` / `fade_out` on the selection) and Add Keyframe (Position, Scale, Rotation, Opacity at the playhead via `Animated::key_at`) |
| K23 | ui/app/actions.rs:216 `AddText`, ui/app/mod.rs add_text | Shift+T places "Text" and shows its box, but the box has no focus. Clicking it and typing gives "TextHello" (run) | Typing right after adding a title fires shortcuts (H, E, L, O). Old text is not replaced | slow | Set a one-shot flag that focuses the Inspector Text box with its text selected; Esc leaves it. Same flag for a double-click on a text clip |
| K24 | ui/retime.rs:150, ui/paste_ui.rs:30, ui/app/windows.rs:9,50, ui/settings_ui/mod.rs:167, ui/cheatsheet.rs:167, ui/app/recovery.rs:299, whatsnew.rs:34, import_ui.rs:27, files.rs:630,818, io_ui.rs:41,373, inspector.rs:923 | Speed / Retime stays after Enter and Esc (run), covering the Library. The others have no Esc handling (source) | Dialogs pile up over panes | slow | One helper `esc_closes(ctx, &mut open)`: Esc, nothing focused, top window. Enter = Apply / Paste in retime.rs and paste_ui.rs |
| K25 | ui/app/drops.rs:122,129, ui/app/timeline_pane.rs:241 | A file dropped on the timeline that is already in the Library is placed with no undo step (source: `import_files` pushes only for new files) | One Undo takes back the placement AND the edit before it | slow | `push_undo_labeled(before, "Place media")` when `undo.len()` did not grow in `import_files` |
| K26 | ui/timeline/mod.rs:2275 | Lock / ripple / magnetic clicked in the track header are not undoable; the same three from keys or palette are (source) | Undo after a mis-click on the lock undoes an earlier edit | polish | Push "Lock track" etc. like `toggle_track_flag` |
| K27 | ui/app/actions.rs:177,187 (Mark In / Out) | I twice at the same time adds a second undo row (run) | Empty undo step | polish | Return when the point is unchanged; use `commit` |
| K28 | ui/app/library_pane.rs:237 `add_in_order` | Add from the Media Browser: import and placement are two undo steps (source) | First Undo removes the clip but keeps the asset | polish | Skip the second push when the import just pushed |
| K29 | ui/app/feedback.rs:85 `toast_undo` | The toast's Undo stays 10 s and runs a plain Undo (source) | After another edit it undoes that edit instead | polish | Store `undo.len()` in the toast; hide the button when it changed |
| K30 | ui/app/actions.rs:46 | Undo of Duplicate or Delete leaves nothing selected (run) | Needs a re-select before retrying | polish | Keep the selection ids in `UndoEntry` and restore those that exist |
| K31 | ui/find_ui.rs:103 | Find: arrows do not move in the results, Enter takes the first (source) | The second match needs a click | polish | Copy the palette's Up / Down (palette.rs:793) |
| K32 | ui/timeline/mod.rs:704 | Esc clears a gap or band, not the clip selection (source; Ctrl+Shift+A does) | Common habit does nothing | polish | Esc with no drag, tool = Select and nothing focused: Deselect |

K1, K9 and K15 are one small change in `ui/mod.rs` plus callers. K20-K22 need a `ToolDef` row each (agents.md).

## Flows by keyboard only

| flow | today | gap |
|---|---|---|
| Import, place | Ctrl+I (native picker), Shift+V insert / B overwrite at the playhead; or Ctrl+K name, Alt+Enter "Add at playhead" | |
| Select | Ctrl+A, A / Shift+A, Ctrl+Shift+D, Ctrl+K clip name | K20, K11 |
| Cut | Up / Down, arrows, Ctrl+B | |
| Trim | Q, W, or U then `[` `]` Ctrl+`[` Ctrl+`]` E; Shift+U side | K12, K13, K14 |
| Move | `,` `.` Shift+`,` Shift+`.`; Ctrl+X, Ctrl+V | K21 |
| Delete, duplicate | Delete closes the gap, Backspace leaves it; Ctrl+D | K16, K17 |
| Title | Shift+T; text needs a click | K23 |
| Fade, keyframes | no command | K22 |
| Transition | Ctrl+Shift+T, Ctrl+T (needs a selected clip) | |
| Marker | M; Shift+Up / Down | |
| Export | Ctrl+M reruns the last export; Ctrl+E opens the Export page, then a click on Export… | press Enter / Ctrl+E again to start |
| Menus | Tab x5, Enter opens File, arrows + Enter run a row (run) | K2, K3 |

Needs a drag today: move to another track, transition length by eye, volume line, rubber band, track reorder in the
header by grip. Clip start / duration is a read-only line in the Inspector (inspector.rs:1101).

## Works well: keep, do not rebuild

- Palette: Ctrl+P, Ctrl+K alias (palette_ctl.rs:64); Up / Down / Tab / Enter / Alt+Enter / Esc, shortcut and
  "why disabled" on the row (palette.rs:770-830). `>` lists every Action.
- Exact modifier matching, free rebinding, conflict check, F1 list (hotkeys.rs:672, cheatsheet.rs).
- Central guard with a toasted reason: `App::enabled` + `act()` (actions.rs:5). K12 only needs more arms.
- `trim_actions::commit` (:44): one labelled step, nothing pushed when refused. The pattern to reuse.
- Timeline drags: one step on release, Esc cancels, a click without a move pushes nothing (timeline/mod.rs:704, 2714;
  tests.rs:1738-2087). Inspector drag = one step (run). Multi-clip edits = one step (tests.rs:1193, 1545).
- Text box typing is one step (run: "Hello" = 1). Delete toasts "Deleted 2 clips" with Undo (run).
- Layout moves are in the same undo order, own History filter. 200 steps, Redo on Ctrl+Shift+Z and Ctrl+Y.
- Playhead timecode field: click, type, Enter, Esc (preview.rs:706).
- Enter commits and Esc cancels in Library rename, palette, Set Value, gallery save, name windows.
- Clicking elsewhere always releases a text field, so shortcuts return. Esc returns to the Select tool (tools.rs:1161).
- Popups stay open while the pointer leaves; `menu::check_keep` leaves toggles open (menu.rs:118).

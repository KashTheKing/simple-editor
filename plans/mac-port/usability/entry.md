
# Exact entry: findings for Skydive

Repo: branch feat/mac-port. Nothing in it was edited or built.
Checked on screen = done in a hidden instance of the existing `target/debug/simple-editor` at 1600x900, fed through the
app's own in-process `ui.input` events (no desktop input), then captured. Source = read in the code only.
Renders and scripts (`v-*.png`, `s2.py` .. `s5.py`) are not kept.

Severity: blocker = no field sets it, or plain typing gives a wrong / no result. slow = possible, but by a detour or
with no visible result. polish = the rest.

## Blockers

| id | file:line | What a screenshot shows today | Why it stops Skydive | Smallest additive fix |
|---|---|---|---|---|
| E1 | src/ui/inspector.rs:1101 (line), 1096 (tooltip) | A selected clip shows one grey read-only line, "V1 · 00:00:00:00 · 8.0 s". Duration is rounded to 0.1 s; end and source in are nowhere (source in only in the hover tip). | No field for clip start, end, duration or source in. Detours: start = Cut, type time, Paste (checked on screen, exact); trims = type time, then Q / W; source in = only one frame per Alt+, / Alt+. press (trim_actions.rs:82). A frame-exact result cannot be read back. | A "Timing" fold, open, above Transform, with Start, End, Duration, Source In for a single selected clip, built from `prop_field_val` + the time field of E8. Existing ops: Start = `move_clips(expand_links, dt, 0, None)` (editing.rs:403); End and Duration = `trim_edges` (trim.rs:261; it checks neighbours and locks); Source In = `slip` (trim.rs:181). Do NOT use `trim_clip` (trim.rs:38): it has no neighbour or lock check and ignores linked clips. `move_clips` has no lock check either, so test `locked_of` first. `trim_edges` takes linked edges only if you list them. Refusals: see E5. Show the duration as a timecode in the grey line too. |
| E2 | src/ui/preview.rs:706-739 | Clicking the time under the preview opens a text box, but its text is not selected and the caret is at the end. Typing 00:00:05:00 gives "00:00:00:0000:00:05:00", clipped by the 100 pt box. Enter: the playhead does not move, no message (checked on screen). | This is the one exact playhead entry, and every detour above uses it. Click, type, Enter silently does nothing. Works only with select-all first (checked: Ctrl/Cmd+A, type, Enter goes to 00:00:05:00). | Select all when it opens: store a `CCursorRange::two(0, len)` in the TextEdit state, as palette.rs:892 already does for its caret. Give the TextEdit a fixed id. Also accept Tab as commit, and keep the box open with a red outline when `parse_timecode` returns None. Shared with the Source monitor through media_bar.rs:212, so both are fixed. |
| E3 | src/ui/mod.rs:821-826 (`format_time`) vs 860 (`parse_timecode`) | At 29.97 fps, typing 00:00:18:00 + Enter shows 00:00:17:29 (checked on screen). | Display counts frames at the rounded rate (30), the parser multiplies by real seconds. They disagree at 23.976 / 29.97 / 59.94: 0.6 s off at 10 min, 3.6 s at 1 h. A time copied off the screen and typed back lands elsewhere. Whole-number rates are fine. | In the 4-part arm: `((h*3600+m*60+s) * fps.round() + f) / fps`. Add a round-trip test for 23.976 / 29.97 / 59.94 beside `parse_timecode_parses_every_form` (mod.rs:997). hh:mm:ss, mm:ss and bare seconds can stay real time; say so in the tooltip. |

## Slow

| id | file:line | What a screenshot shows today | Why it slows Skydive | Smallest additive fix |
|---|---|---|---|---|
| E4 | src/ui/mod.rs:114 (`edit_start`) | Nothing. | Number fields apply every keystroke, and each changed digit pushes an undo step. Typed 1, 2, 3 in Position X: undo gave 12, then 1, then 0 (checked on screen). "One edit = one undo" is broken for all typed numbers, and Esc does not restore the old value. The Speed row also tries 2 % and 20 % on the way to 200 %. (Esc: source.) | In `edit_start`, start on a typed change only if it is the first since `r.gained_focus()` (a temp bool under `r.id`). One place covers every `Gesture::note` field. The hand-written copies in time_remap_ui.rs:225 and 238 should call `edit_start`. For Speed, also add `.update_while_editing(false)` (inspector_audio.rs:218). |
| E5 | src/ui/inspector_audio.rs:253 | Speed, typed 50, Enter: the field goes back to "100 %" with no message (checked on screen, a clip follows it). | `set_speed` returns false when the longer clip would hit its neighbour; the row drops that. Skydive sees a value that will not stick. The Speed / Retime window does say why (retime.rs:73, 90). | When it returns false, show retime.rs `NO_ROOM` under the row in `warn_fg_color`, as that window does. Same for E1's fields. |
| E6 | src/ui/mod.rs:204 (◀ ▶), 239 (name), `key_button_at`, `key_reset_at` | After Tab no field looks focused. | Tab commits, but from Position X it takes 5 Tabs to reach Position Y. The stops between are the ◀ ◆ ▶ buttons and the row name. Tab, Tab, Enter added a keyframe (checked). While one holds focus, `wants_keyboard_input` is true, so Ctrl+Z, Space, I and O do nothing (hotkeys.rs:629; checked with undo). | Use `Sense::CLICK` in place of `Sense::click()` for these (egui 0.33: the same without FOCUSABLE). Tab then goes field to field. Keys stay reachable by the value's right-click menu. |
| E7 | src/ui/preview.rs:602, src/ui/timeline/mod.rs:1826 | In / Out are two small blue marks and a band. No number anywhere on the Edit page (checked on screen). | Can be set exactly (type time, then I or O), but not read back or corrected by typing. | With no clip selected, add In and Out rows to the Project form (inspector.rs, by Max length at 657), E8 fields, only-valid order as `drag_mark` does (preview_pane.rs:289). Show "In – Out" text in the preview bar when marks are set. |
| E8 | src/ui/markers_ui.rs:649, 656; subtitles_ui.rs:348, 361; animator.rs:3870; effects_ui.rs:325, 337; browser and time-remap lengths | Readouts are timecodes (the marker row says 00:00:00:01); the fields are seconds ("0.03 s"). | A timecode typed in these fails to parse and the old value comes back with no message (source: egui `default_parser` is a plain number parse). So does a unit: "10 px" in Position X was dropped (checked). | One shared helper in ui/mod.rs, e.g. `time_field(&mut t, fps)`: DragValue + `custom_formatter(timecode)` + `custom_parser(parse_timecode(s, fps, t))` + `update_while_editing(false)`. zones_ui.rs:80-90 is the pattern to lift. `update_while_editing(false)` matters: else "+10" is added again on each keystroke. Put it in `ui.push_id(clip.id)` so a click on another clip cannot commit to that one. The value box needs about 90 pt (estimate) (`PROP_VAL_W` is 72). For suffix fields, strip the suffix in the parser, as Opacity does (inspector_text.rs:369). |
| E9 | src/ui/app/trim_actions.rs:57; set at src/ui/timeline/mod.rs:160, 1476, 1482 | U (Select Nearest Edit Point) changes nothing on screen (checked). No timeline code paints `edit_point`; only the optional Trim View uses it. | The keyboard trim / roll route ([ ] Ctrl+[ ] E) acts on something invisible. With none selected, or with no spare media, the keys do nothing and say nothing (checked: "[" at a cut whose right clip starts at source 0). Exact roll = U, type the time, E. | Paint the point: an accent bracket at `x_at(ep.t)` on its track, side shown by the bracket. In `nudge_edit_point`, `ExtendEdit` and `do_slip`, `app.toast(..)` on refusal (the In/Out arm in the same file already does this). |
| E10 | src/ui/timeline/menus.rs:244 (`clip_menu`: no entry) | No "Move to Track" anywhere. | Another track needs a drag, or Cut, click the lane, reset the time, Paste (the target is `last_track`, actions.rs:335). That works for the pasted start only; a mis-click on a clip changes the target. | Clip menu ▸ "Move to Track" ▸ track names, calling `move_clips(ids, 0, dtrack, kind)`. Or a Track dropdown in E1's Timing fold; the zone form has one to copy (zones_ui.rs:62). |
| E11 | src/ui/export_ui.rs:1196, 1391 | With In / Out set, the Export page still says "0:20.0" and shows no range (checked). The switch "Export In/Out range only" is inside the closed Advanced fold and lists no times. | Easy to export the whole timeline by mistake; the range is not visible. | When `has_range`, show the checkbox outside the fold with the range after it as weak text (`timecode(a) – timecode(b)`), and E7's fields there. The summary length already follows the box. |
| E12 | src/ui/animator.rs:3793, 3859; src/ui/curves.rs:1422; src/ui/timeline/menus.rs:164 | A key's exact time and value: only by right-click or double-click on a small diamond in the Animator ("Set Value and Time…"). The timeline's diamond menu has Easing and Delete only. The Curves dialog sets the value, not the time. | Needs a hit on a ~10 pt target. For a new key there is a good route: type the time, then type the value in the Inspector (keyed property). Moving a key in time has only the Animator dialog. | Add "Set Value and Time…" to the timeline key menu, and Time to the Curves dialog, reusing the Animator's window and `set_key`. Focus its first field on open. |
| E13 | src/ui/palette.rs:741-749, 879-881 | `:timeline.set_in_out` opens a form with "in" and "out" boxes, neither focused. | Typing goes nowhere until a box is clicked (checked). `:` is not in the footer hints. Forms that take `clip_ids` cannot work: a typed number is not an array (tools_helpers.rs:48), and ids are never shown. | Focus the first field when the form opens. Add `:` to the hints. In `arg_form_to_json` leave `clip_id(s)` empty = the selection. Low priority once E1 and E7 exist. |

## Polish

| id | file:line | Today | Fix |
|---|---|---|---|
| E14 | src/ui/timeline/mod.rs:1561 (4 pt handle) (Alt+scroll at 732) | Track height: no menu, key or number. | Track menu ▸ "Height" ▸ Small / Medium / Large, setting `track.height` (24 to 300). |
| E15 | src/ui/app/timeline_pane.rs:67; animator.rs:1328 | Timeline zoom is a slider with no number (− / + / Fit buttons and Ctrl +/- exist). The zoom level is not needed for an edit. | Optional: the visible length beside the slider. |
| E16 | src/ui/inspector_footage.rs:211, 226 | Zoom slider's "100 %" is a label, not a field. Scale X (linked) sets the same value exactly. | Make the label a DragValue. |
| E17 | src/ui/inspector_audio.rs:431 | A video clip's own Fade in / out are in the closed "Blend and fades" fold, below the visible part. The open Audio fold has its own "Fade in". | Nothing required; keep the fold names. |
| E18 | src/ui/zones_ui.rs:80, 90 | Zone From accepts "+10", but counts it from 0, not from the current value. | Falls out of E8's helper. |
| E19 | src/ui/markers_ui.rs:655 | Marker length can be typed only once it is above 0; the field has no name ("+"). | Always show it, with a "Length" label. |
| E20 | src/ui/timeline/mod.rs:934 | A selected gap is hatched but its length is not shown. E1's Start field then sets any gap. | Optional: the length as text in the hatch. |

## Where each quantity stands

| Quantity | Exact today? | Where |
|---|---|---|
| Playhead | Yes, after select-all (E2), whole fps only (E3) | time under the preview |
| In / Out | By the playhead + I / O; no field (E7) | {, } buttons, Timeline ▸ Mark |
| Clip start | Cut, type time, Paste; ±1 / ±10 frames with , . (E1) | no field |
| Clip end, trims | Type time, then Q / W (E1) | Timeline ▸ Trim |
| Duration | No (E1) | read-only, 0.1 s |
| Source in / out | ±1 frame slip only (E1). Source monitor: type time there, then I / O | no field |
| Roll | U, type time, E (E9) | Timeline ▸ Trim |
| Split at time | Type time, Ctrl+B | Clip menu |
| Track | No direct way (E10) | |
| Speed | Yes; silent refusal (E5) | Inspector ▸ Transform |
| Gap | Close: click it, Delete. Exact length: no (E1) | |
| Fades | Yes, seconds | Inspector ▸ Blend and fades, Audio |
| Transition length | Yes, 0.1 to 5 s | click the band ▸ Inspector |
| Transition position | Yes, four named places | band menu ▸ Move To |
| Keyframe value / time | Value yes; time of a new key by the playhead; move a key: Animator only (E12) | Inspector, Animator |
| Volume, pan | Yes, dB / -1..1 | Inspector ▸ Audio, Mixer |
| Position, scale, rotation, crop | Yes | Inspector ▸ Transform |
| Text size, box padding and radius | Yes | Inspector ▸ Text. No separate text-box width exists. |
| Shape and mask size | Yes (polygon points: no) | Inspector ▸ Shape, Mask |
| Marker time | Yes, seconds (E8) | Markers ▸ open the row |
| Caption start / end | Yes, seconds (E8) | Subtitles rows |
| Effect zone | Yes, timecode | zone form |
| Export range | Only from In / Out (E7, E11) | Export ▸ Advanced |
| Zoom, track height | No number (E14, E15) | |

## Works well: keep it

- Number fields: one click starts typing with the text selected; Enter commits and shows the result; Tab commits; out-of-range clamps (click, typing, Enter and Tab checked; the clamp is from egui source).
- `parse_timecode` (src/ui/mod.rs:842): HH:MM:SS:FF, HH:MM:SS, MM:SS, seconds, +N / -N frames, +1.5s / -2s, tested. Reuse it for every time field.
- `prop_row` / `prop_field_val` (src/ui/mod.rs:295, 335): named, aligned value boxes, easy to read at 1280 wide.
- Position, Scale, Rotation, Crop, Speed are open and visible as soon as a video clip is selected; its linked sound's Volume, Pan and fades are one scroll below.
- Transitions: length, ease and direction in the Inspector, bulk over a selection (inspector.rs:291); Move To menu (timeline/menus.rs:91).
- Time, then command: once the playhead is typed, Split, I / O, Q / W, M and Paste all land exactly on it.
- Effect zone form (zones_ui.rs:80-90): the only timecode fields in the app. The model to copy.
- Max length (inspector.rs:845) accepts 90, 1:30, 1h 30m and shows the result.
- Animator "Set Keyframe" (animator.rs:3857): exact value and time, Enter applies, one undo.
- Speed / Retime (retime.rs:127): shows old and new duration before Apply, and says why a speed is refused.

## Order

E2 and E3 (a few lines each), E4 and E6 (one shared place each), E8's helper, then E1, E7 and E11 on top of it, then E5, E9, E10, E12.

## Not checked on screen

E8's marker / caption / effect fields, E10, E12 and E19 are from source. The transition field was read in source; the
band was only seen drawn.

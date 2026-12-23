# Desktop tests for Skydive

Simple Editor through its visible window: screenshots, mouse, keyboard, scrolling. No app tools, no MCP server, no recording
features, so macOS asks for no permission. Do the cases in order: each one goes on from the last.

`scripts/skydive-walk.sh` does the same cases from inside a debug build it makes itself, with synthetic input and without the
system's file panels, and passes all 16. What it cannot show is what these tests are for: the real mouse and keyboard, the file
panels, focus.

## Before the first case

Run in the repo's folder, in Terminal:

```sh
[ -d "dist/Simple Editor.app" ] || scripts/bundle-mac.sh --release      # the app as users get it, for this Mac (about 7 minutes)
scripts/skydive-media.sh            # dist/skydive/: media/, and an empty out/ and profile/
S="$PWD/dist/skydive"
open -n --env SE_QUIET=0 --env APPDATA="$S/profile" --env LOCALAPPDATA="$S/profile" "dist/Simple Editor.app"
```

- `profile/` holds the app's settings for these tests: the user's own settings and projects stay untouched. Do not start the
  app from the Dock or Finder for them, it would use the real ones.
- `SE_QUIET=0` because a build inside `simple-editor-wt/` otherwise takes itself for a test run and asks nothing at the start.
- An app made by `scripts/bundle-mac.sh` without `--release` works too: a debug build, slower, and the folder in `profile/` is
  then `SimpleEditor-Dev` instead of `SimpleEditor`. The checks take either.
- Leave `SE_BACKGROUND` unset: with it the file panels never open.
- Needs `ffmpeg` and `ffprobe` (`brew install ffmpeg`) and `python3`.
- Media: `first.mp4` (8 s, bars with a big seconds counter), `second.mp4` (6 s, a moving pattern), `music.wav` (20 s), all quiet tones.
- To start over: quit the app, run `scripts/skydive-media.sh` again.

After a case, in Terminal (it reads the files only): `python3 scripts/mac/skydive_check.py 4` prints `PASS case 4`, or `FAIL` and
what it found. The check line below each case says what that looks at.

## Reading the window

- Top row: Home, then the menus File, Edit, Clip, Timeline, Playback, Window, Help, then the pages Edit, Color, Audio, Export, then the project's name. "Edit" is there twice: the MENU is left, beside File; the PAGE is in the white group.
- Bottom row (the status line): what is selected at the left; the tool, snapping and "Paused" / "Playing" at the right.
- A dot before the project's name means unsaved changes.
- Panes on the Edit page: Library (left), Preview (middle), Inspector (right), Timeline (below).
- "The time" is the timecode at the lower left of the Preview, above In, Out and Marker.
- A selected clip has a blue outline, and its name at the top of the Inspector.
- Click a clip on its name at its top left. The name of a file is also in the Library: read which pane you are in.
- A value box: one click selects what is in it. Type, then Return. Escape keeps the old value.
- In a file panel: Cmd+Shift+G, type a folder's full path, Return.
- Messages come at the lower right for 5 to 12 seconds. "Little free space on the cache drive" may be one of them: ignore it.

## Cases

### 1. Start, and keep controls visible

1. Start the app as above. **Shows:** the Home page ("New", "Projects") under the window "Welcome to Simple Editor".
   - Click `Next` until `Finish` appears (three times, four with two or more displays), then `Finish`. Change nothing: the format
     stays on "Keep the default".
   - If a question about two screens is up: click `Keep one screen`.
   - On Home click the card `Blank`. **Shows:** the Edit page of a project "Untitled", with "Drop video, audio or images here" in the Library.
2. Click `File`, then `Settings…`. **Shows:** a window "Settings" with a row of tabs.
3. Click `Appearance`, then `Keep controls visible`. **Shows:** a tick in its box, and names under the icons at once (Select, Crop, Text... on the picture; Home, Jobs, Quick export at the top), and beside those above the timeline (Selection, Razor, Ripple Edit, Snapping...).
4. Press `Escape`. **Shows:** Settings is gone.

Also in the menu: `Window` ▸ `Keep Controls Visible`.

**Pass:** the names are there. Check 1: the profile's settings say it is on.

### 2. Import, and save

1. Click `Import media…` in the Library. **Shows:** the system's file panel.
2. Cmd+Shift+G, type `<repo>/dist/skydive/media`, Return. Click one file, press Cmd+A, click `Open`. **Shows:** first.mp4, music.wav and second.mp4 in the Library with 0:08.0, 0:20.0 and 0:06.0, and a card "Match project to this video?".
3. Click `Match`. **Shows:** the card is gone.
4. Click `File` ▸ `Save Project As…`. In the panel type `trip` as the name, go to `<repo>/dist/skydive/out`, click `Save`. **Shows:** "trip" in the top row without a dot, message "Project saved".

**Pass:** `ls dist/skydive/out/trip.sedit`. Check 2: the three files are in the project.

### 3. Place clips

1. Click `first.mp4` in the Library. **Shows:** its row is highlighted.
2. Click `Add to Timeline` under the list. **Shows:** first.mp4 on tracks V1 and A1 from 0:00 to 0:08.
3. Click `second.mp4` in the Library, then `Append` beside Add to Timeline. **Shows:** second.mp4 after it, from 0:08 to 0:14; 00:00:14:00 at the right of the Preview's seek bar.
4. Press Cmd+S. **Shows:** no dot before "trip".

`Add to Timeline` places at the playhead (the red line), `Append` after the last clip.

**Pass:** check 3: both clips, picture and sound, at 0 and 8 s.

### 4. Cut

1. Click the clip `first.mp4` on V1. **Shows:** first.mp4 in the Inspector, both its parts outlined.
2. Click the time. **Shows:** a box with 00:00:00:00 selected. Type `00:00:06:00`, Return. **Shows:** the time reads 00:00:06:00, the red line is at 0:06, a 6 in the picture.
3. Click `Clip` ▸ `Split at Playhead` (Cmd+B). **Shows:** two first.mp4 clips that meet at 0:06, on V1 and A1.
4. Click the short second one, then the menu `Edit` ▸ `Delete and Close Gap`. **Shows:** second.mp4 starts at 0:06; message "Deleted 2 clips".
5. Press Cmd+S.

**Pass:** check 4: 0 to 6 s and 6 to 12 s, on both tracks.

### 5. Exact trim and move

1. Click `second.mp4` on V1. **Shows:** in the Inspector, under Timing: Start 00:00:06:00, End 00:00:12:00, Duration 00:00:06:00.
2. Click the value beside `Duration`, type `00:00:04:00`, Return. **Shows:** End 00:00:10:00, a shorter clip, its sound too.
3. Click the value beside `Start`, type `00:00:08:00`, Return. **Shows:** the clip and its sound from 0:08 to 0:12, a gap before it.
4. Again `Start`, `00:00:06:00`, Return. **Shows:** no gap, End 00:00:10:00.
5. Press Cmd+S.

**Pass:** check 5: second.mp4 at 6 s, 4 s long, on both tracks.

### 6. Change the order

1. With second.mp4 selected click `Clip` ▸ `Move Earlier`. **Shows:** second.mp4 from 0:00 to 0:04, then first.mp4 to 0:10.
2. Press Cmd+S and run check 6: it passes here, with the order turned round.
3. Click `Clip` ▸ `Move Later`. **Shows:** first.mp4 is first again, second.mp4 at 0:06.

**Pass:** check 6 after step 2.

### 7. Music: length, volume, fade

1. Click the time, type `0`, Return. **Shows:** 00:00:00:00.
2. Click `music.wav` in the Library, then `Add to Timeline`. **Shows:** a clip music.wav on a new track A2.
3. Click that clip. **Shows:** Timing and Audio in the Inspector.
4. `Duration`: type `10`, Return. **Shows:** 00:00:10:00.
5. `Volume`: type `-12`, Return. **Shows:** -12.0 dB, the line across the clip lower.
6. Scroll down with the pointer over the Inspector until `Fade out` is on screen. `Fade out`: type `2`, Return. **Shows:** 2.0 s, a slanted line at the clip's end.
7. Press Cmd+S.

**Pass:** check 7: 10 s long, -12 dB (0.251), 2 s fade.

### 8. Title

1. Click `Clip` ▸ `Add` ▸ `Add Text Clip` (Shift+T). **Shows:** a clip "Text" on V2; the Text box in the Inspector has the keyboard.
2. Type `Hello Skydive` straight away. **Shows:** those words in the picture and on the clip, nothing else changed.
3. Press `Escape` (leaves the box; until then every letter goes into the title). Press Cmd+S.

**Pass:** check 8: one title with these words.

### 9. Transition

1. Click `second.mp4` on V1, then `Clip` ▸ `Transition` ▸ `Add Last Used Transition` (Cmd+T). **Shows:** a pale block "Cross Fade" on the cut at 0:06; message "Cross Fade (1.00 s)".
2. Click the block on V1. **Shows:** "Transition" in the Inspector with Kind, Duration, Ease.
3. `Duration`: type `0.5`, Return. **Shows:** 0.50 s, the block on V1 half as wide (the sound's block stays 1 s).
4. Press Cmd+S.

**Pass:** check 9: a 0.5 s cross fade, and everything from the cases before.

### 10. Undo and redo

1. Press Cmd+Z once. **Shows:** the block on V1 is wide again; message "Undid Change transition".
2. Click the menu `Edit`. **Shows:** the first rows name what they do: "Undo Add Last Used Transition", "Redo Change transition".
3. Click the `Redo` row. **Shows:** 0.50 s again; message "Redid Change transition".
4. Press Cmd+S.

**Pass:** check 10: the same as after case 9.

### 11. Leave the project and open it again

1. Click `File` ▸ `New Project`. **Shows:** the Home page; "trip" under Projects with a picture and the buttons Rename, Open Folder, Open.
2. Click `Open` in that row. **Shows:** the timeline as it was, "trip" at the top without a dot.

**Pass:** check 11, and the title, the cut and the music are on the timeline.

### 12. Export and check

1. Click the page `Export`. **Shows:** the Export pane (presets above; Speed, Target size, File below), the Jobs pane at the right.
2. Click the name beside `File` (trip_edit), press Cmd+A, type `trip-final`. **Shows:** trip-final beside .mp4.
3. Click the button with a folder beside .mp4, go to `<repo>/dist/skydive/out`, click `Open`. **Shows:** "out" on the button.
4. Click the blue `Export…`. **Shows:** a save panel with trip-final. Click `Save`.
5. Wait a few seconds. **Shows:** in Jobs "✓ Done trip-final.mp4" with Play and Open Folder. It stays until the next export.

**Pass:** check 12, or by hand:

```sh
ffprobe -v error -show_entries stream=codec_type,width,height:format=duration -of compact dist/skydive/out/trip-final.mp4
# one video stream 1280x720, one audio stream, duration 10.0 (+- 0.07)
ffmpeg -v error -y -ss 1 -i dist/skydive/out/trip-final.mp4 -frames:v 1 dist/skydive/out/frame1.png    # the bars, a 1, "Hello Skydive"
ffmpeg -v error -y -ss 6 -i dist/skydive/out/trip-final.mp4 -frames:v 1 dist/skydive/out/frame6.png    # both clips mixed
```

### 13. Text that is no time

1. Click the page `Edit`. Click the time, type `abc`, Return. **Shows:** the box stays open with abc selected, a red-brown outline; the red line has not moved.
2. Press `Escape`. **Shows:** the old time.
3. Click `second.mp4` on V1, the value beside `Duration`, type `abc`, Return. **Shows:** 00:00:04:00 as before.

**Pass:** no dot before "trip"; check 13: nothing in the file changed.

### 14. A move without room, a trim without sense

1. With second.mp4 selected: `Start`, type `00:00:03:00`, Return. **Shows:** "No room" in brown-orange under Start, the value 00:00:06:00 again, the clip not moved.
2. With the red line at 0:00: `Timeline` ▸ `Trim` ▸ `Trim End to Playhead (Tail)`. **Shows:** message "The playhead is outside the clip"; the clip is as long as before.

**Pass:** press Cmd+S; check 14: still the same project.

### 15. A cancelled export

1. `File` ▸ `New Project`, then the card `Blank`. **Shows:** an empty project "Untitled".
2. `Clip` ▸ `Add` ▸ `Add Text Clip`, type `Long title`, press `Escape`.
3. Scroll down with the pointer over the Inspector until `Timing` is on screen. `Duration`: type `10:00`, Return. **Shows:** 00:10:00:00.
4. Page `Export`, click `Export…`, name it `long`, folder `<repo>/dist/skydive/out`, `Save`. **Shows:** in Jobs "Running (1)", "Export · long.mp4", a bar with the time left (one to three minutes).
5. Click `Cancel` in that row. **Shows:** "– Cancelled long.mp4" in Jobs.

**Pass:** `ls dist/skydive/out/long*` finds nothing (check 15).

### 16. Leaving with unsaved work

1. Click `File` ▸ `New Project`. **Shows:** "Unsaved changes" with, from the left, Discard, Cancel and Save (filled).
2. Press `Escape`. **Shows:** the question is gone, the title is still on the timeline.
3. Press Cmd+Q. **Shows:** the same question. Click `Discard`. **Shows:** the app is gone.

**Pass:** check 16: trip.sedit is as it was.

## Known limits for a screenshot-only operator

- **Shrunk pictures.** Names under icons are 9 pt: look at a full-size picture when a screenshot is scaled below about 1280 wide.
- **Small windows.** Use 1280 x 800 or more. Below about 1200 wide the project's name and its dot are not shown, and only Home and Jobs have their names at the top; near the smallest size the last pages are in a `More` menu beside the others. In a narrow Library, Search and Filter are a second row. At 1280, Bold and Italic of a title are in a row "Style" of their own, and on the Audio page only the middle one of the Inspector's keyframe buttons is there.
- **Small targets.** A clip's edge is 10 pt wide, the fade handle at its corner 10 pt, the volume line an 8 pt band. Use the values in the Inspector instead of dragging these.
- **Same words twice.** "Edit" (menu, page), Format and Resolution (Export pane: the first ones change the project, those under Video the file), "Duration" (Library column, Inspector).
- **Rows move.** A first title or music clip adds a track, so tracks shift down: take a new picture before clicking the timeline.
- **One clip on the timeline.** The Preview then shows a player's time (0:00:00) without In, Out and Marker. Clicking it still takes a typed time.
- **Messages cover the right end of the timeline** for up to 12 s. They have no close button.
- **Long lists.** The Window menu is higher than an 800 pt window: scroll it. A title's Timing is below its Text settings: scroll the Inspector.
- **Where the pointer is decides.** Keys such as Delete go to the pane under the pointer (outlined in blue with the setting on). Rest it over the Timeline before Delete.
- **Hold Option alone** for half a second and the Navigator covers the window: a card of pages, panels and jobs. Escape closes it, a click on a tile runs it.
- **The assistant's box** ("Ask about this clip...") lies over the lower part of the picture while a clip is selected. Its × folds it to a small `Ask` button in the corner; `Ask` is grey while the box is empty. No case needs it.
- **The wheel over the timeline zooms** it; Shift and the wheel move it sideways. The time at the right above the timeline ("0:00.0–0:14.3") is what is on screen: click it for set lengths.
- **Typing goes to the open box.** After a title, press Escape before using a shortcut.
- **Only on hover:** explanations (tooltips), among them why a greyed row is greyed, and the whole path of a file.
- **Playing makes sound.** No case needs it; Space plays and stops.
- **Not covered:** recording (asks for Screen Recording and the microphone), HTML layers (need a browser), dragging files in from Finder.

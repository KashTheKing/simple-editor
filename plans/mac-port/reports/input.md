
Area: input (keyboard, pointer, clipboard, how shortcuts are shown). Branch mac/input, 3 commits on 3189c64. (feat/mac-port has moved on since; not merged or rebased.)

## Done
- `src/mac/keys.rs` (new): an egui Plugin whose `input_hook` runs in `Context::begin_pass`, so also for immediate (popped-out) windows. Command and Control both become the app's ctrl + command. While a widget holds the keyboard, key events stay raw, so text fields keep ⌘←, ⌥←, ⌘⌫, ⌃A / ⌃E, IME and typed Option characters.
- Left to the system when Command is held: ⌘Q, ⌘W, ⌘H, ⌘M, ⌘`, ⌘Tab, ⌘Space, ⇧⌘3/4/5, ⌥⌘Esc and all ⌃⌘ combinations. The same chord on real Control still runs a binding (⌃Tab, ⌃Space), and is shown with ⌃.
- ⌃⌘F becomes the app's F11, for editor, player and HTML editor alike.
- Mac defaults: Go to Start / End ⌘← / ⌘→, Delete and Close Gap ⇧⌫, Ripple Delete In/Out ⇧⌘⌫, Play to Out ⌥Space, Quick Export ⌘⏎, shortcuts sheet ⌘/. Each Windows key also works while nothing else is bound to it (Home, End, ⌦, F1, ⌃Space, ⌃M).
- Delete key (⌫) on the timeline = Delete and Leave Gap, as in Resolve; ⇧⌫ or fn+delete closes the gap. ⌫ also removes in Library, Curves, Nodes, Transcript and closes a selected gap.
- Control+click is a plain right click (press and release translated once; no modifier left on it).
- Scrolling: an NSEvent local monitor drops momentum after a ⌘ / ⌃ zoom or ⌥ resize; mouse-wheel zoom is capped per event. In the curve graph, beat aligner, animator and visualizer camera a swipe keeps one direction and stops zooming when the fingers lift. Two fingers pan a zoomed Preview / Source.
- Display: `Hotkeys::show` / `text` give ⌃⌥⇧⌘ signs; `format` and the new `chord` are the stored "Ctrl+Shift+X" (settings, MCP). `hotkeys::words("… (Ctrl+S)")` translates the hard-coded texts. F1 search understands "cmd shift z".
- RESERVED and the presets have Mac versions. Windows keymaps load.
- Import: `src/keymaps/import_mac.rs` (new). Mac folders for Premiere, Resolve, CapCut; Mac `.kys` format; Final Cut Pro `.commandset` (new menu entry and file type).
- Clipboard: ⌘V with a picture or files is detected by the key's letter, so it follows the layout. In the Assistant, files copied in Finder attach instead of pasting their names. Finder drops read ⌘ / ⌥ / ⇧ from the system.
- Script completion also on ⌃Space.

## Verified, and how
- Unit tests: 33 under `mac::` plus the importer's, all passing; includes real NSEvents through the monitor's function, text editing, IME commit, several windows.
- In the running app (background window, scratch profile), with NSEvents sent to our own window by a temporary probe that is not in the branch: ⌘A, ⌘→, ⌘P then typing with ⌘← and ⌥S, Control+click opens the clip menu, ⌘click adds and removes, ⌫ lifts, ⇧⌫ closes the gap, ⌘Z, ⌫ in the Library, ⌘/ sheet, momentum dropped after a ⌘ scroll, rebinding (⌘Y refused, ⌥⌘K stored as Ctrl+Alt+K), player ⌘→ goes to the next file. Key events were sent straight to the window because it was not the key window.
- Looked at PNGs: menu, sheet, palette, Settings ▸ Hotkeys, Import menu.
- Final Cut parser: Apple's shipped Compressor / MainStage command sets on this Mac; command names from a public Final Cut set. Premiere: key numbers from a real Windows `.kys`; the Mac tags (`modifier.command`, `modifier.opt`, `platform macintosh`) come from another project's parser source, not from a Mac file.
- Full suite (`--skip bench`), run before the last test-only commit: 2768 passed, 34 failed. I read the messages of about ten: Windows paths, the missing icon font, encoders, audio timing. None of the 34 is an input, hotkey or keymap test, but I had no list of the 31 baseline failures to compare with name by name. After the last commit only `mac::` was run again.

## NOT verified
- Real fingers on a trackpad: pinch, momentum feel, swipe direction. No hardware gesture was made.
- Real ⌘V with a picture or Finder files, in the timeline and the Assistant (it would have overwritten the user's clipboard); only the key detection is tested.
- A real Finder drag with ⌘ / ⌥ / ⇧; only the flag mapping is tested.
- ⌃⌘F entering full screen in the app (it would have taken over the screen); only the translation is tested.
- Dead keys and an input method typed by hand; tests feed the resulting events.
- A Mac-made `.kys` and a Resolve `.txt` exported on a Mac: no sample here.
- Non-US keyboard layouts. ⌘/ needs Shift on a German one; F1 still works there.
- The Windows build: not compiled. Shared-line edits only wrap a literal in `hotkeys::words`, swap `format` for `show` or `text` for `chord`, or call `take_delete`; each returns the same on Windows. Two spots are more than that: the "Any" filter line in settings_ui/import.rs is split in two, and some helpers in keymaps/import.rs became `pub(super)`.

## For the merge
- Window area: a native menu item with ⌃⌘F takes the key before the app and F11's picture-only mode never runs; leave it without a key equivalent or send Action::Fullscreen. No equivalents on ⌘C / ⌘V / ⌘X / ⌘A / ⌘Z. ⌘W and ⌘M reach egui unfolded (`command` set, `ctrl` not). This branch only reserves ⌘Q / ⌘W / ⌘M / ⌘H / ⌘`; it does not make them act.
- Fonts area: ⏎ is a "?" box today; ⌘ ⌥ ⇧ ⌫ draw, the others I did not look at. Needed: ⌃⌥⇧⌘⌫⌦⏎⇥⎋←→↑↓, in the monospace family too.
- `mac::input::v_down` is gone: use `mac::keys::paste_down`.
- `no_ui_text_names_the_windows_keys` scans src/ui and src/player: a new "Ctrl+…" text from another branch fails it until wrapped in `hotkeys::words`.
- Capture area: the recording stop key (`Ctrl+Shift+F9`, its hint and parser) is untouched.
- `--dump-hotkeys` on a Mac writes Mac signs; generate website/docs/shortcuts.md on Windows or give it both columns.

## Changelog
On a Mac: shortcuts use ⌘ and are shown with Mac symbols; Control+click is a right click; the delete key deletes, ⇧⌫ also closes the gap; pinch zooms and two fingers pan; ⌃⌘F is full screen; Quick Export is ⌘⏎, Go to Start / End ⌘← / ⌘→, the shortcuts sheet ⌘/. Shortcuts can be imported from Final Cut Pro and from Mac versions of Premiere.

## Follow-up ideas
- Windows bug, left alone: the Premiere importer there does not match the real `.kys` file I checked. It reads special keys as Windows key codes (Adobe uses its own numbers: 42 = Left, 2 = Backspace), and many command names in its table do not occur in that file. `import_mac.rs` has working versions of both.
- F9 / F10 (paste at top / insert) need fn on a MacBook.

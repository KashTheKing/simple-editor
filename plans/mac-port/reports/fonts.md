Area: fonts. Branch mac/fonts, everything committed. No dependency added; no Windows line deleted or changed (git diff has zero '-' lines in src), only #[cfg]/#[cfg_attr] attributes and macOS twins.

## Done
- Icon font: assets/fonts/SimpleEditorIcons.ttf (81 KB, macOS build only) + MIT-FluentSystemIcons.txt, built by scripts/mac-icons.py (fontTools; upstream pinned by commit and SHA-256; deterministic). 134 icons at the Segoe codepoints: the 133 of appendix C plus U+10FFFC (forward 10, which the player composes on Windows). Em-square cells, ascent = em, descent = 0, so layouts do not shift. 12 are drawn in the script because Fluent has nothing fitting (window buttons, tape, compare, light, transition, sequence, sliders, slideshow, loudest volume). It also holds 379 one-colour text symbols and emoji, because macOS only has colour bitmaps egui cannot draw; that fixed the inventory's tofu (film, eye, folders, media keys, circled i) with no change to those panes.
- UI fonts: src/mac/fonts.rs. SF for text, Menlo for code, then icons/emoji, Apple Symbols, Menlo, Han fonts ordered by the user's language, 20 script fonts. All memory-mapped. SF is a variable font whose default is its 28 pt headline shape; egui cannot set a variation, so 8 bytes of our private mapping are patched to make optical size 17 the default (checked against ab_glyph's real opsz=17; a font laid out otherwise is left alone). Scales (SF 0.95, Menlo 0.913) match Segoe UI's widths and Consolas' 0.55 em. The app asks for no semibold anywhere in its UI, so none is loaded.
- Text clips: src/engine/text_mac.rs. New text defaults to Helvetica Neue. About 50 Windows/Office font names map to an installed family and weight; the project keeps its saved name. Bold and weight work on the variable System Font. A character the font lacks is drawn by one that has it, emoji in one colour. The picker hides private "." families and those with no outlines. HTML layers' font stack uses the same map; the HTML editor's completion lists Helvetica Neue and Menlo.
- Theme: follows the system's light/dark. Fixed on macOS: on a light Mac the default settings (theme "system" + the dark preset) drew black headings on dark panels; a preset's own base now wins. By reading, Windows has the same fault; it was left as is. The accent is a fixed blue on Windows too, so nothing to follow.

## Verified, and how
- Unit tests (macOS twins of the two icon tests check the embedded font has an outline for every Glyph and player icon): em-square and centring of icons, every script and symbol, every non-ASCII character in the app's own strings, baselines, SF at size 17, Consolas width, stand-ins and weights, picker, real bold, fallback in clips, theme.
- By eye: icon contact sheet (every icon and emoji), Glyph::ALL through egui, all seven pages empty, and Edit, Animate and Audio with a project loaded, home, menus, context menu, font picker, Settings (General, Assistant, Social), player with its flyouts and menu, title bar, a title sheet, light and dark. Copies in (scratch) reports/fonts-shots/ (the player picture predates the baseline fix, so its Han character still rides high; the fix was seen in the editor and is unit-tested).
- Start-up, interleaved runs of the original build and this one on a busy machine: "theme + fonts" 22-35 ms before, 1.1-1.5 ms after; first frame about 684-723 ms before, 661-684 ms after (one cold outlier dropped); player 243-255 ms before, 224-237 ms after.
- Full suite: 2759 passed, 30 failed. 29 of the 30 also fail in the baseline run; the other, connecting_loads_the_index_once, failed because my scratch profile already held library items and passes with a clean one. After that run only an #[allow] and a comment changed; checked with cargo check, not re-tested.

## NOT verified
- The Windows build: not compiled here.
- macOS 13-26 and Intel: only this macOS 27 M1. Missing files are skipped, and a differently built SF falls back to its headline shape.
- Changing light/dark while the app runs: only launches in each mode were tried (light by a per-app preference on a renamed copy, removed afterwards). winit does send the change event, by reading.
- ~/Library/Fonts: empty on this Mac; fontdb scans it, by reading.
- 1x (non-Retina) displays: all pictures are 2x.
- Settings pages other than the three above were not looked at.

## Incident
My first app launch (20:25, before env.sh had the no-focus shim) took keyboard focus: the scratch project shows a marker and a Match Frame message I did not send, so a couple of the user's keystrokes most likely landed there. Only the scratch profile was affected. Every later launch used the shim.

## For the merge
- Shared files with small hunks: player/chrome.rs, player/mod.rs, ui/tools.rs, theme.rs, settings.rs, model/text.rs, engine/html.rs, ui/html_code.rs, mac/mod.rs (one line at the end).
- A new Segoe codepoint anywhere needs a row in scripts/mac-icons.py; the tests catch it for Glyph and player icons, not for the step and flag constants in ui/media_bar.rs.
- Never call ctx.set_fonts with these definitions on a running context: egui compares the bytes and would read every mapped file. Use mac::fonts::install.
- --screenshot does not exit when the project is dirty (the unsaved prompt waits).
- For packaging: include MIT-FluentSystemIcons.txt with the other font licences.

## Changelog / docs
- macOS: the app's icons, SF and Menlo text, and file names in other scripts and with emoji.
- macOS: titles from Windows projects use the closest Mac font and weight; other scripts and one-colour emoji draw in any title font.
- README / notes: credit Fluent UI System Icons (MIT); how to run scripts/mac-icons.py.

## Follow-up ideas
- Colour emoji in titles; shaping and right-to-left order (Arabic is unjoined and left to right, as on Windows).
- The light-mode preset fix for Windows too.
- tools/se-html's font file table (add-ons area) still names Windows files.

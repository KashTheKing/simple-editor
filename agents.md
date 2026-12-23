# Agent Guide — Simple Editor

Read this file, [goals.md](goals.md), and [notes.md](notes.md) before touching this project.
They hold the constraints, priorities, and running history that the code alone doesn't carry.
If a request conflicts with something in goals.md (e.g. it would blow the binary-size budget
or add a dependency), flag the conflict instead of silently proceeding.

## What this project is

A fast, native video trimmer/editor for Windows and macOS written in Rust (eframe/egui). See
[ARCHITECTURE.md](ARCHITECTURE.md) for the technical contracts (module layout, project format,
render pipeline) and [CHANGELOG.md](CHANGELOG.md) for what's shipped. This file is about *how
to work on it*, not what it does.

## Toolchain constraints (do not violate without asking)

- egui/eframe is pinned to **0.33** because the installed rustc is 1.89 (egui ≥0.34 needs
  1.92+). Don't bump egui without bumping the toolchain first, and don't do that silently.
- Decode is Windows Media Foundation (`windows` crate) primary, `ffmpeg.exe` child process
  fallback/export. No libclang on the machine — no ffmpeg-sys, no bindgen-based crates. On a Mac: AVFoundation through
  objc2 (already in the tree through eframe), the same `ffmpeg` fallback.
- One source tree for both systems. A new Windows API call needs its macOS twin and the other way round
  (ARCHITECTURE.md, "Platforms"); see "Working on macOS" below for checking the system you are not on.
- New dependencies are a last resort — see [goals.md](goals.md) for the size/dependency budget.
  If you think one is justified, say so explicitly and why the stdlib/existing deps don't cover it.

## Verification (run before declaring anything done)

1. `cargo test` — 1430+ unit/integration tests (a few ignored by design — perf benches, see #4).
2. `cargo run -- --selftest` — real media end-to-end smoke test, including an `idle_repaint` step.
3. `cargo run -- <video> --screenshot x.ppm` then `ffmpeg -i x.ppm x.png` and actually view the
   PNG for UI/rendering changes. Type-checking is not feature verification — look at the output.
4. For perf-sensitive changes: `cargo test bench_4k_preview -- --ignored --nocapture` (dev build: benchmarks never use `--release`).
5. Perf gate (playback-affecting changes): `cargo build` then `scripts/perf-bench.ps1 -Synthetic` (runs the dev exe) (builds an ffmpeg testsrc stress
   project, plays it in a scratch profile, appends a row to `perf_log.csv`). It FAILS if dropped frames > 0,
   worst gap > 50 ms, or any metric is >10% worse than the previous `perf_log.csv` row with the same label.
   `-Project <file.sedit> -Label x` benches a COPY of a real project (no gate). `playback.trace {secs}` (MCP)
   dumps a Chrome-trace JSON of the instrumented spans (`src/perf.rs`).
6. No size check here: **release builds and the size gate happen only in the release step** (see "Size
   gate" and "Releasing"), once, after every branch for that release is merged together.
   On a Mac every script here has a `.sh` twin (see "Working on macOS").
7. Structural parity, enforced by the build itself but worth checking by eye before you push: every
   new `Action`/`Gesture`/`Pane`/`pub fn ...(&mut self)` on `Project` has a matching `ToolDef` row;
   every new pane/overlay/window has its own `assert_no_idle_repaint_<context>` test; every new Luau
   `-- @on <event>` hook has exactly one real `fire_hook(...)` call site (not just a declared event
   name). See "Concurrent worktree protocol" above for why these three are load-bearing across a
   multi-workstream plan, not just this one PR.

Known test-harness gotchas that look like product bugs but aren't (modifier state on
`RawInput` vs. per-event, double-click timing in synthetic clocks, `consume_shortcut` logical
matching, `cargo fmt` reformatting the whole crate): see the `simple-editor-test-pitfalls`
memory, or ask — don't re-debug these from scratch.

### Working on macOS

- **Toolchain**: Rust 1.89 there too: `rustup toolchain install 1.89`, then `cargo +1.89 …` (a Mac's default is usually
  newer; the `.sh` scripts pick 1.89 through `scripts/mac-env.sh`). Xcode's command line tools give the SDK and the C++
  compiler. If Xcode and the Command Line Tools are of different versions and the build fails in the SDK or the linker:
  `export DEVELOPER_DIR=/Library/Developer/CommandLineTools`.
- **Scripts**: `perf-bench.sh --synthetic`, `launch-bench.sh`, `size.sh`, `library-index.sh`, `docs-shots.sh` and
  `release.sh` are the twins of the `.ps1` ones (options at the top of each). Rows they add to the shared CSVs start with
  `macos-` and are compared only with each other. `scripts/bundle-mac.sh` makes a debug `dist/Simple Editor.app`: use the
  bundle for anything about Finder, the Dock or permissions, `cargo run` for the rest.
- **A scratch profile**: `APPDATA=<dir> LOCALAPPDATA=<dir>` work on macOS too. Use one for every test launch, and another
  one for `cargo test`: the suite fails on a profile the app has run in (`connecting_loads_the_index_once`).
- **Somebody else's desktop: `SE_BACKGROUND=1`, always.** The app then never becomes active, takes no keys and stays behind
  the user's windows (`mac::launch`, `mac::window`), makes no sound and asks no first-run questions. File panels don't open in such a
  run. Never move the user's mouse, type into their session, write their clipboard or trigger a permission prompt; full
  screen, real drags and the prompts are for a person (or Skydive) to try. Don't wrap the app in `/usr/bin/timeout`, and end
  your instance by PID.
- **Driving the window from inside** (debug builds): `SE_MAC_PROBE='wait 1000; dump start; tap Import media…; quit'`
  sends events to our own windows only and writes what AppKit says to `SE_MAC_PROBE_OUT`; the steps are listed at the top of
  `src/mac/probe.rs` and `src/mac/walk.rs` (a control is found by the words painted on it).
  `scripts/skydive-walk.sh` runs the main flows this way in a throw-away profile, saves a picture of each step and checks
  the files: run it after a change to import, timeline, Inspector, export or dialogs, and look at the pictures. The same
  cases for a real mouse are in `plans/mac-port/skydive-tests.md`; keep both in step.
- **Windows code must still type-check**, and a Mac can do that: `scripts/check-windows.sh` (and `--tests`), about a minute
  the first time. It is `cargo check --target x86_64-pc-windows-gnu` with a fake C++ compiler: checking never links, and the
  only C++ in the tree (Luau) is not looked at, so its "compiler" writes empty files. Needs
  `rustup target add x86_64-pc-windows-gnu --toolchain 1.89`; builds into `target/check-windows`. It says nothing about
  linking or behaviour, and runs no test: `.github/workflows/ci.yml` builds and tests on both systems, and is the only check
  of the Mac side for somebody on Windows.

### Build performance

Clean `cargo build --release` takes ~20 min; a `cargo-timings` run showed **62% of that is one
step**: the final `simple-editor` crate's codegen/link under `lto = "fat"` + `codegen-units = 1`
(a deliberate size-diet tradeoff in `[profile.release]`, not a bug — don't "fix" it). `cargo test`
and plain `cargo build` never hit this: they use the dev profile (no LTO, many codegen units) and
are fast/incremental. Consequences for how you verify:

- Default to `cargo test` / `cargo build` (dev) for iteration and for step 1-3 of Verification
  above. **Debug (dev) builds only, for every agent and session**: no `--release`, no `release-fast`,
  no size check during feature work, fixes, reviews or benchmarks. Benches and the perf gate run the dev
  exe (its deps are opt-level 3, playback work is MF/GPU; a release build costs minutes per try and
  changes nothing a bench is looking for). `--release` exists only in the release step (see
  "Releasing"): one build of the merged release, the size gate, the shipped exe.
- Make worktrees with `scripts/worktree.sh <name> <branch>`: each worktree gets its OWN `target/`,
  pre-seeded with hard links to the main tree's compiled dependencies. A change then rebuilds only
  the `simple-editor` crate, incrementally (~20 s + ~20 s for the whole test suite), with no lock
  shared between worktrees. (A single shared target dir made every worktree rebuild the whole crate
  in turn behind one lock: 25-30 min per test run with several agents.) For an existing worktree:
  `scripts/worktree.sh --seed <path>`. Iterate with `cargo test <module>`; run the full suite once
  before the PR.
- Test per PR, not batched across a group — `cargo test` is cheap/incremental so there's no real
  time saved by batching, and batching only delays feedback and makes bisecting harder.

To try a change out, run the dev exe (`target/debug/simple-editor.exe`, in a scratch profile). The user's
taskbar exe (`target/release/simple-editor.exe`) is replaced only by the release step.

### Size gate

`scripts/size.ps1 [-Note "<reason>"]`: builds `--release`, appends `<git-sha>,<bytes>,<note>` to
`size_log.csv` (repo root), and prints the delta against the previous row. **Run it only in the release
step**, once, on the merged release branch (never per feature branch or per PR); the release PR body
carries the `size:` line. The thresholds, measured release against release:

- **≤ +64 KB**: fine, no explanation needed.
- **> +64 KB**: needs a `size: +N KB — <reason>` line in the release PR body explaining why.
- **> +300 KB**: needs a *named* offset (what got smaller elsewhere, or an explicit size-budget
  decision recorded in goals.md) — not just a bigger reason string.

`size_log.csv` is one of exactly two files with `.gitattributes merge=union` (the other is
`CHANGELOG.md`) — see "Concurrent worktree protocol" above for why that pair and no `.rs` file ever
gets that treatment. Current baseline: **13.5 MB** at 1.2.0 (last row of `size_log.csv`; it was 11.60 MB at
wave-3-complete, `86c1793`, and the Pro plan + Creator Kit added ~1.1 MB on purpose) —
see `size_log.csv`'s last row and ARCHITECTURE.md's "Size & idle-CPU gates" section for the full
history (pre/post size-diet, and the wave-1-3 feature growth on top of it).

## Workflow

### Branching

Non-trivial features/fixes get their own git worktree, not a branch checked out in-place:
```
git worktree add ../simple-editor-wt/<name> -b <type>/<name>
```
(`fix/`, `feat/`, `chore/` prefixes.) Small one-line fixes can go straight on a branch in the
main tree. Never work directly on `main`.

### Commits & PRs

- Conventional-ish commit messages, focused on *why*.
- Only commit when asked. Never `git push --force` to `main` or skip hooks.
- Open PRs against `main` on `KashTheKing/simple-editor` via `gh pr create`.

### Multi-agent work

For large changes, this project has used: split by module → parallel agents → merge → a
dedicated playback/perf-review pass → multi-lens review → verify → per-file-group fixups. Don't
default to this for small tasks — it's for genuinely large, module-spanning work.

### Concurrent worktree protocol

The UI/UX overhaul (`plans/ui-overhaul/`) is the reference example: 23 workstreams across 5 waves,
each its own git worktree, merged without ever sharing a hunk. The shape any future multi-workstream
plan should copy:

- **Wave shape**: wave 0 is *serial* — a small number of foundational refactor/registry/schema PRs
  that must land one after another before anything else starts (never run these concurrently, even
  if the diffs look disjoint — later waves depend on the registries/schema wave 0 creates). Waves 1-3
  run ≤8 worktrees concurrently once wave 0 is fully merged. A workstream that itself depends on
  another same-wave workstream doesn't belong in that wave — give it its own later, serial wave (see
  `docs-refresh`/wave 4, which depends on three wave-3 branches and could not be concurrent with
  them).
- **Marker-section rule**: when a shared table is pre-seeded with one `// ---- ws:<name> ----`
  comment line per workstream (the five `TOOL_TABLES`/`ACT_HANDLERS`/`FRAME_HOOKS`/`WINDOW_DRAWERS`/
  `PANE_DRAWERS` registries in `src/ui/app/mod.rs`, `src/hotkeys.rs`'s `actions!` macro, `src/ui/
  tools.rs`'s `Glyph` enum/`ALL`/`from_name`/`draw_glyph`, `Settings`/`Project`/`App`/`Pane::ALL`),
  edit **only your own marker line/section** — never a neighbour's, even if it looks like a trivial
  fix. See ARCHITECTURE.md's "Registries" section for the full table-by-table breakdown and current
  contents.
- **`.gitattributes merge=union` scope**: exactly two files, `size_log.csv` and `CHANGELOG.md`
  (both append-only text, safe to union-merge). **Never** add `merge=union` to a `.rs` file — Rust
  sources rely on disjoint hunks plus the compiler/test suite catching a bad merge, and a union merge
  on code can silently duplicate a row or leave two conflicting definitions compiling side by side.
- Every PR that adds an `Action` variant, a `Gesture`/`GestureKind` variant, a `Pane`, or a
  `pub fn ...(&mut self)` on `Project` must add a matching `ToolDef` row in the same PR
  (`every_edit_op_has_a_tool`/the `OP_TOOLS`/`OP_INTERNAL` test fails the build otherwise). Every new
  pane/overlay/window needs its own `assert_no_idle_repaint_<context>`-named test (copy the pattern
  from an existing one — it's a naming convention repeated per test file, not a shared helper
  function; see ARCHITECTURE.md's "Size & idle-CPU gates"). Every new Luau `-- @on <event>` hook
  needs exactly one real `fire_hook(...)` call site, owned by the workstream that introduces the
  triggering action — document it, don't just declare the event name and assume a later PR will wire
  it (docs-refresh's own review trail caught exactly this gap once; see `docs/customizing.md`).

## Where things are (1.2.0)

Read this before searching the tree. Longer map: [ARCHITECTURE.md](ARCHITECTURE.md).

| Area | Where | Notes |
|---|---|---|
| MCP server and tool registry | `src/mcp/`, `src/ui/app/tools_*.rs` | one `ToolDef` row per tool; ~300 tools; the list with arguments is `docs/customizing.md` |
| Assistant (agent pane, tasks, comments) | `src/ui/assistant_*.rs`, `src/ui/app/assistant_ctl.rs`, `src/engine/agent.rs` | backends: Claude Code, Codex, custom command, external agent over MCP |
| HTML + CSS layers | `src/engine/html.rs` (headless Edge over DevTools), `src/ui/html_ui.rs`, `src/ui/app/html_ctl.rs` | `html.*` tools; `se:` meta tags are specified in `library/README.md` |
| Web Page Snapshot | `src/engine/webcap.rs`, `html_ctl.rs`, `tools/browser-extension/` | `.mhtml` unpacker; Downloads watcher imports what the extension saves |
| Shader effects / transitions | `src/engine/gpu*.rs`, `library/effects`, `library/transitions` | `shader.check` compiles without changing the project |
| Online library | `src/engine/library.rs`, `src/ui/app/library_ctl.rs`, `library/` | `library/index.json` is generated by `scripts/library-index.ps1`; never edit by hand |
| Skills | `src/engine/skills.rs`, `library/skills/` | Markdown with a `---` header; `/name` in the Assistant |
| Help menu / bug reports | `src/ui/app/menus.rs`, `.github/ISSUE_TEMPLATE/` | Help ▸ Report a Bug… opens the issue form with the version filled in |
| Background removal add-on | `src/engine/bgremove.rs`, `src/ui/app/bgremove_ctl.rs`, `src/ui/bgremove_ui.rs`, `tools/se-matte/` | optional download (`library/bin/bgremove.json`); matte cache format in notes.md "bg-removal" |
| Plugins (plugin.json, install from GitHub, Luau panels, sandbox) | `src/engine/plugins/`, `src/ui/app/plugins_ctl.rs`, `examples/plugins/` | format and runtime spec: `docs/plugins.md` |
| Visualizer Helper add-on | `library/plugins/visualizer-helper/`, `src/engine/vizhelp/`, `src/ui/app/vizhelp_ctl.rs`, `Project::viz` | a library plugin (From the Library); the hand build it automates: `plans/visualizer-helper.md` |
| User guide | `website/docs/*.mdx` | Docusaurus; published by `.github/workflows/docs.yml` on pushes to `main` |

### If you are an AI agent driving the running app

1. Turn the MCP server on (Settings ▸ General, default port 7337) and use `/se-coedit`. `tools/list` is the
   source of truth for what exists; `editor.context` shows the selection, playhead and open project.
2. Group a multi-step change with `edit.begin` / `edit.end` or `edit.batch` so the user gets one undo step.
3. Look at your work: `render.frame` returns a real image, `render.contact_sheet` a grid of frames,
   `html.check` and `shader.check` test a layer or shader without touching the project.
4. With the guard on (default), `export.*`, `project.open/new`, `settings.set`, `scripts.run`, `tasks.run`,
   `media.convert`, `skills.save/delete` wait for the user's Allow. Ask for them in one batch, don't retry in a loop.
5. The user prefers **tasks and scripts over chat** and vendor-neutral wording in the app's own text.
6. Never launch the app with a file argument to test (it starts a full-screen player), and never
   `taskkill /IM simple-editor.exe`: that closes the user's own editor. Kill a test instance by PID.
   On a Mac likewise: no `killall`, no `pkill`.

## Reporting bugs and triage

Users report bugs from **Help ▸ Report a Bug…**, which opens `.github/ISSUE_TEMPLATE/bug_report.yml` on
GitHub with the version prefilled; feature ideas use `feature_request.yml`; questions go to the Discord
(`config.yml` links it and turns blank issues off). The user-facing instructions are
`website/docs/report-a-bug.mdx`. When you triage an issue:

- Reproduce it with the steps given before changing anything; a crash report's `crash.log`
  (`%APPDATA%\SimpleEditor\crash.log`, on a Mac `~/Library/Application Support/SimpleEditor/crash.log`) holds the panic
  and the last autosave. A dev build's folder is `SimpleEditor-Dev`.
- Fix it with a regression test named after the report (see the Verification list above), then
  `/se-fix`. Reference the issue (`Fixes #N`) in the PR so it closes on merge.
- `crash.log` can contain a user's clip names and paths: don't paste it into public comments.

## Releasing

A release is one PR titled `release: X.Y.Z` plus a tag and a GitHub Release. The 1.2.0 release is the
reference.

1. Bump `version` in `Cargo.toml` (and let cargo refresh `Cargo.lock`); rename the `## Unreleased`
   heading in `CHANGELOG.md` to `## X.Y.Z` and make sure each user-visible change has a line.
2. Update the docs that describe behaviour: `README.md`, this file's "Where things are", `ARCHITECTURE.md`,
   `docs/customizing.md` (re-take the tool count from a live `tools/list`), `website/docs/`, `goals.md`'s
   Achieved list, and `notes.md`.
3. Verify: `cargo test`, `cargo run -- --selftest`, then `scripts/size.ps1 -Note "release X.Y.Z"`
   (release build, about 7+ minutes) and report the size change.
4. Squash-merge the PR into `main` (the docs site redeploys from `main`), then
   `git tag vX.Y.Z <merge commit>` and push the tag.
5. `scripts/release.ps1` builds both downloads into `dist\` (the app and `simple-editor-setup.exe`, the
   installer / updater / uninstaller from `tools/se-setup`, which must stay under 1 MB) and prints their sizes
   and SHA-256. `gh release create vX.Y.Z dist/simple-editor.exe dist/simple-editor-setup.exe --title
   "Simple Editor X.Y.Z" --notes-file <notes>`: the notes follow the previous release's shape (a download
   line, the docs link, then the changelog sections). The app asset must be named exactly
   `simple-editor.exe`: the installer and `update.exe` look for that name and verify it against the
   digest GitHub shows for the asset.
6. The Mac download, on a Mac with the certificate (needs `rustup target add x86_64-apple-darwin --toolchain 1.89`):
   `SIGN_ID="Developer ID Application: …" NOTARY_PROFILE=<name> scripts/release.sh` writes
   `dist/SimpleEditor-X.Y.Z-macos.dmg` (one app for both kinds of Mac) and prints its size and SHA-256. Make the profile
   once with `xcrun notarytool store-credentials`. Without the two variables the signature is ad hoc: good to try, but
   macOS refuses a downloaded copy until the user allows it. (Signing and notarising have not been run yet.) Attach the
   `.dmg` to the SAME release as `simple-editor.exe`: `gh release upload vX.Y.Z dist/*.dmg`. Log the sizes with
   `scripts/size.sh --bin … --arch arm64 "release X.Y.Z"`, and the same for x64.
7. The Mac add-on programs (`se-html`, `se-matte`, `se-sam2`, `demucs`), when they changed or were never published: this
   order, or users get a 404. (a) `SIGN_ID=… scripts/build-helpers-mac.sh` builds both architectures and writes manifests
   with the hashes of the signed files; (b) upload exactly those files to the release each manifest names, never
   `--clobber` a Windows file, and make a new helper release with `--latest=false` (the Windows updater takes the newest
   release and looks for `simple-editor.exe` in it); (c) only then copy the manifests to `library/bin/`, add their rows to
   `BUNDLED_MAC` in `src/engine/library.rs` and commit. The manifest on `main` is the switch.
8. Write the Discord announcement from the changelog (short, plain, emoji headings).

## Live co-editing (MCP)

The app itself hosts an MCP server (`src/mcp/`) so an agent can edit the *live, running*
project — not just the files on disk. It speaks Streamable HTTP JSON-RPC on
`127.0.0.1:<port>/mcp`, toggled from in-app Settings. Tool calls are forwarded to the UI thread
and applied through the normal undo stack. Use `/se-coedit` to connect. Prefer this over
hand-editing the `.sedit` JSON project file when the user has the app open and wants to see
changes live.

## Slash commands (`.claude/commands/`)

| Command | Use for |
|---|---|
| `/se-fix` | Fix a bug or change the behavior of an existing feature |
| `/se-plan` | Turn a feature/change idea into GitHub issue(s) with an implementation plan |
| `/se-implement` | Implement a specific plan or GitHub issue |
| `/se-coedit` | Connect to the app's live MCP co-editing server |
| `/se-goal` | Record a new goal/priority in goals.md (no implementation) |
| `/goal` | Record a goal in goals.md **and** implement it now |
| `/se-notes` | Append a note to notes.md |
| `/se-verify` | Run the verification paths above and report status against goals.md budgets |
| `/se-review` | Review the current diff against this project's goals and conventions |

## UI conventions

- **UI labels are just the name: a label, header, menu row or section title never carries an explanation after it ("Transitions", not "Transitions - how it arrives or leaves"). No dash or colon tails, no asides. If something needs explaining, that goes in the tooltip.**
- **Anything in the UI that points at something else is a button that takes you there: text never just names another tab, pane, tool or setting ("pick one in the Gallery's Effects tab"). Put a button beside it that opens that place and brings it to the front.**
- **A button that opens a panel (a pane, panel or window, like the top bar's Performance and Jobs) toggles it and is lit while it is open: a click opens it in front, a click while it is on screen closes it, and the button shows the accent fill exactly while the panel is on screen (closed some other way, the light goes out). Use `App::toggle_panel(pane)` for the click and `App::pane_drawn(pane)` as the on state; on the title bar draw it with `titlebar::panel_toggle_button`, elsewhere `tools::icon_button(.., active: open)`. A text link that only takes you somewhere ("Open the Jobs panel") stays a plain go-to.**
- **Labels avoid absolutes and lead with what the thing is, then the item: "Properties - Ellipse", not "Ellipse - every key". No "every", "all", "whole", "always" in a title or header to describe scope (standard command names like Select All are fine).**
- **UI list/row layout: any vertical list of rows is laid out as a table with fixed, aligned columns [drag handle][arrow][label, fills and truncates][fixed value columns][fixed right-aligned controls]; controls never float after variable-length text; form fields use two aligned columns (labels at one x, inputs at one x); reorder = drag handle + up/down + Alt+Up/Down, one undo step; use the shared helper (`ui::list_rows`).** A list is `Rows::new(...)`, one `rows.row(...)` per row (the row's body, if open, is drawn by the
  caller right after it), then `rows.finish(ui)` returns the move (`Moved::Slot` from a drag, `Step` / `Indent` from
  Alt+arrows) for the caller to apply as ONE undo step. `ui::thread_ui` is the reference user; its test checks the
  control x positions are identical across rows of different text lengths. Retrofit a list when you touch it; do not
  hunt through the app for others.

## Things to never do

- Don't bump egui/eframe past 0.33 without a toolchain bump and explicit sign-off.
- Don't add a dependency to save a few lines of code — see goals.md's dependency budget.
- Don't run bare `cargo fmt` and commit the result — it reformats the whole crate (pre-existing
  drift). Format only the files you touched, or diff-check before committing.
- Don't call egui's `.context_menu(|ui| …)` / `ui.menu_button(…)` directly - use `ui::menu::context` /
  `button` / `sub`. egui compiles its popup code once per body closure (~30 KB of exe each; see the
  size-recovery note in notes.md), and a test fails on direct calls.
- Don't claim a UI change works without actually rendering it (screenshot or live app).
- Don't treat a failing headless UI test as a product bug before checking the known
  test-harness pitfalls above.
- Don't silently drop the proxy/DXVA/cache perf work's invariants (e.g. selective cache
  invalidation tests exist on purpose — see ARCHITECTURE.md and the stack memory).

## Registry protocol (UI/UX overhaul, wave 0b+)

The 23-workstream UI/UX overhaul (`plans/ui-overhaul/`) needs concurrent worktrees to add code
without ever sharing a merge hunk. `refactor/registries-schema-hooks` (wave 0b) landed the
mechanism; every later workstream follows it.

**The 23 workstreams, in the fixed wave-then-name order every shared table uses:**

wave 0: `registries-schema-hooks`, `size-diet`, `split-god-files` — wave 1: `audio-analysis`,
`audio-dsp-automation`, `color-engine`, `command-palette`, `forgiveness`, `player-rate-loop`,
`snap-engine`, `trim-model` — wave 2: `canvas-handles-monitor`, `export-deliver`,
`inspector-gallery`, `layout-modes-onboarding`, `media-library`, `source-monitor`,
`timeline-trim-gestures`, `transcript-captions` — wave 3: `pro-monitor`, `pro-timeline`,
`text-titles` — wave 4: `docs-refresh`.

**The five dispatch registries** (`src/ui/app/mod.rs`): `TOOL_TABLES` (`&[&[ToolDef]]`,
flattened by `mcp::tools::all()` for `tools/list`/Luau's `tools()`/the palette),
`ACT_HANDLERS` (`&[fn(&mut App, Action) -> bool]`, tried before `act()`'s match — first `true`
wins), `FRAME_HOOKS`/`WINDOW_DRAWERS` (`&[fn(&mut App, &egui::Context)]`, polled once per frame /
inside `windows()`), `PANE_DRAWERS` (`&[fn(&mut App, &mut egui::Ui, Pane) -> bool]`, tried before
`draw_pane_inner()`'s match). Each is pre-seeded with 23 `// ---- ws:<name> ----` comment-only
marker lines in the order above — landing your feature means replacing YOUR line with a real
entry (e.g. `tools_<ws>::TOOLS,`), never touching a neighbour's line. `hotkeys.rs`'s `actions!`
macro body, `ui/tools.rs`'s `Glyph` enum/`ALL`/`name()`/`draw_glyph()` (3 of its 5 call sites —
`from_name` is generic over `ALL` and needs no per-variant arm), and `Settings`'s struct +
`Default` impl carry the same 23 markers.

**Tool registry:** every MCP tool is a `ToolDef { name, desc, args, kind: ToolKind, run }` living
beside its handler in a `ui::app::tools_<group>.rs` file (a `pub const TOOLS: &[ToolDef]` row per
tool, registered once in `TOOL_TABLES`). `ToolKind::Mutate` replaces per-caller
snapshot/undo bookkeeping — a Project mutator only needs a `pub fn(&mut self)` plus a `ToolDef`
row; `tools_registry_tests::every_edit_op_has_a_tool` fails the build if a new
`src/model/ops/*.rs` fn has neither a `ToolDef` row nor a recorded `OP_INTERNAL` reason.

**Rules for every future PR:** edit only your own marker line/section in each shared table —
never another workstream's line, never a file this wave's plan names as another workstream's
exclusive owner. A PR that adds an `Action` variant, a `Gesture` kind, a `Pane`, or a
`pub fn(&mut self)` on `Project` must add a matching `ToolDef` row in the same PR. No per-PR size
check: the size gate runs once in the release step (see "Size gate" above).

All 23 workstreams (waves 0-4) are now merged into `main`; this section stays as the reference for
the next multi-workstream plan that reuses the same mechanism — see "Concurrent worktree protocol"
above for the generalised version of these rules.

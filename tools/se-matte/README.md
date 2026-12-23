# se-matte

Simple Editor's background-removal helper: MODNet (Fast) or BiRefNet lite (Best) through ONNX Runtime,
DirectML on the GPU with a CPU fallback. A separate program the app starts as a child process
(`src/engine/bgremove.rs`); it is never linked into the app. Part of the optional add-on described in
`library/README.md` (`bin/bgremove.json`) and `website/docs/background-removal.mdx`.

## Protocol

```
se-matte --model <file.onnx> --kind modnet|birefnet --width W --height H [--ep auto|dml|cpu] [--threads N]
se-matte --model <file.onnx> --kind modnet|birefnet --probe [--width W --height H] [--ep ...]
se-matte --version
```

- stdin: frames of exactly `W*H*3` bytes (RGB24, top-down), no headers. stdout: per frame exactly `W*H`
  bytes, an 8-bit matte (255 = subject), in order. EOF on stdin ends the run (exit 0).
- stderr: `ep dml` or `ep cpu` once the first frame (a warm-up on grey) ran; a failure is
  `error: ...` and exit 1. With `--ep auto` a DirectML failure on that first frame (too little GPU memory,
  a driver that cannot run the graph) reloads the model on the CPU.
- Pre-processing: MODNet gets the long side at 512 in multiples of 32, `x/127.5 - 1`; BiRefNet its fixed
  1024x1024 with ImageNet mean / std and a sigmoid on the output. The model output is resized back to
  `W`x`H` bilinearly. The app's temporal smoothing and the Edge control run in the app, not here.

## Build

```powershell
$env:CARGO_TARGET_DIR = "G:\se-target\addon-bg-removal\se-matte"; cargo build
```

The dev profile is optimised (`opt-level = 3`, no debug info): the per-pixel resizing is ours, inference
is `onnxruntime.dll`'s. `ort` is pinned to `=2.0.0-rc.10` (ONNX Runtime API 22, MSRV 1.81, builds on the
repo's 1.89) with `load-dynamic`: the DLL is loaded at run time from beside the exe (or `SE_ORT_DLL`), so
the build downloads no binaries. The add-on's `runtime` part is Microsoft's own 1.22.0 DirectML build.

To ship: copy `se-matte.exe` from the target dir, `gh release create bgremove-v0.1.0 se-matte.exe --repo
KashTheKing/simple-editor --title "Background removal 0.1.0"`, then set the `helper` part's `size` and
`sha256` in `library/bin/bgremove.json` to that file's.

## macOS

Same protocol, with `libonnxruntime.dylib` beside the program and CoreML in DirectML's place: `--ep coreml`, `ep coreml`
(`src/mac.rs`). Measured on an M1 Pro, 512x288 input, ONNX Runtime 1.23.2:

| Model | CPU | CoreML |
|---|---|---|
| MODNet (Fast) | 150 ms a frame | 25 ms on the GPU, 45 ms on the Neural Engine |
| BiRefNet lite (Best) | 8 to 20 s a frame while other builds ran | unusable: with the missing `pad` of its deformable convolutions put into the model it took minutes to compile, then 166 s a frame, and pushed 17 GB to swap. `--ep auto` uses the CPU |

MODNet's input sizes are fixed before CoreML sees the graph; with unknown sizes it was split into pieces and slower than the
CPU. What CoreML compiled is kept in `coreml-cache/` beside the program (50 MB), so later starts take a third of a
second. `SE_COREML_CACHE` moves it.

Build: `scripts/build-helpers-mac.sh se-matte` (its header has the publishing steps).

## Licences

| Part | Licence |
|---|---|
| se-matte (this folder) | MIT |
| `ort` crate (pykeio) | MIT OR Apache-2.0 |
| ONNX Runtime 1.22.0 (Microsoft) | MIT; its `ThirdPartyNotices.txt` is installed beside it |
| DirectML | Windows' own `System32\DirectML.dll` (Windows 10 1903+); not downloaded |
| MODNet (ZHKKKe/MODNet, ONNX by Xenova/modnet) | Apache-2.0 |
| BiRefNet lite (ZhengPeng7/BiRefNet, ONNX by onnx-community/BiRefNet_lite-ONNX) | MIT |

RobustVideoMatting is deliberately not used: it is GPL-3.0.
